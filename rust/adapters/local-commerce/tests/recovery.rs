use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use time::OffsetDateTime;
use ubeeq_commerce::{Error, Result, member::Config};
use ubeeq_local_commerce::{
    SessionKeys,
    identity::{Identity, Profiles},
    issue_local_session, resolve_auth,
};
const SECRET: &str = "synthetic-member-fixture-for-local-tests";

struct Host<'a>(&'a V, bool);
impl Profiles for Host<'_> {
    fn profile(&mut self, _: &Connection, _: &str) -> Result<Option<V>> {
        Ok(Some(self.0.clone()))
    }
    fn create_if_absent(&mut self, _: &Connection, _: &V) -> Result<V> {
        panic!("existing profile")
    }
    fn ordinary_customer(&mut self, _: &Connection, _: &str) -> Result<bool> {
        Ok(true)
    }
    fn authorize_password(&mut self, db: &Connection, user: &str) -> Result<()> {
        assert!(!db.is_autocommit());
        assert_eq!(self.0["userId"], user);
        if !self.1 {
            return Err(Error::AccountUnavailable);
        }
        Ok(())
    }
}
fn node(path: &Path, mode: &str) -> V {
    let output = Command::new("node")
        .arg("tests/recovery.mjs")
        .arg(path)
        .arg(mode)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
struct Fixture {
    dir: PathBuf,
    data: V,
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "commerce-recovery-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        Self {
            data: node(&dir, mode),
            dir,
        }
    }
    fn sdk(&self) -> Connection {
        Connection::open(self.dir.join("sdk.sqlite")).unwrap()
    }
    fn commerce(&self) -> Connection {
        Connection::open(self.dir.join("commerce.sqlite")).unwrap()
    }
    fn state(&self) -> V {
        node(&self.dir, "inspect")
    }
    fn auth(&self, field: &str, allow: bool) -> Result<Option<V>> {
        let sdk = self.sdk();
        let mut identity = Identity::new(&sdk, Host(&self.data["profile"], allow))?;
        resolve_auth(
            &mut self.commerce(),
            "tenant",
            SECRET,
            &mut identity,
            &Config::default(),
            self.data[field].as_str().unwrap(),
            OffsetDateTime::now_utc,
        )
    }
    fn exchange(&self, field: &str) -> Result<V> {
        let sdk = self.sdk();
        let mut identity = Identity::new(&sdk, Host(&self.data["profile"], true))?;
        issue_local_session(
            &mut self.commerce(),
            "tenant",
            SessionKeys {
                token: SECRET,
                encryption: SECRET,
            },
            &mut identity,
            &Config::default(),
            self.data[field].as_str().unwrap(),
            OffsetDateTime::now_utc,
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn initial_setup_matches_node_and_does_not_revoke_siblings() {
    let f = Fixture::new("initial");
    assert_eq!(
        f.auth("token", true).unwrap().unwrap(),
        f.data["reference"]["auth"]
    );
    assert_eq!(f.state(), f.data["reference"]["state"]);
    assert!(f.auth("other", true).unwrap().is_some());
}
#[test]
fn interrupted_change_preserves_receipt_and_rechecks_triggering_session() {
    let f = Fixture::new("change");
    assert_eq!(f.auth("token", false), Err(Error::AccountUnavailable));
    let state = f.state();
    assert_eq!(state["phase"], "applied");
    assert_eq!(state["effect"], f.data["reference"]["state"]["effect"]);
    assert_eq!(state["sessions"], 2);
    // A sibling may trigger reconciliation but cannot use the revoked credential.
    assert_eq!(f.auth("other", true), Ok(None));
    assert_eq!(f.state(), f.data["reference"]["state"]);
    assert_eq!(
        f.auth("token", true).unwrap().unwrap(),
        f.data["reference"]["auth"]
    );
    assert_eq!(f.state(), f.data["reference"]["state"]);
    assert!(matches!(
        f.exchange("prior"),
        Err(Error::AuthenticationRequired)
    ));
    let issued = f.exchange("sdk").unwrap();
    assert!(issued["token"].is_string());
    f.sdk()
        .execute("UPDATE ubeeq_accounts SET roles_json='[\"Creators\"]'", [])
        .unwrap();
    assert_eq!(f.auth("token", true), Err(Error::StandardSignInRequired));
}
#[test]
fn completion_failure_rolls_back_revocations_and_retries() {
    let f = Fixture::new("change");
    f.commerce()
        .execute_batch(
            "CREATE TRIGGER interrupt BEFORE UPDATE ON commerce_records
 WHEN NEW.kind='memberAccount' AND (SELECT count(*) FROM commerce_records WHERE kind='session')=1
 BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
        )
        .unwrap();
    assert_eq!(f.auth("token", true), Err(Error::Storage));
    let state = f.state();
    assert_eq!(state["phase"], "applied");
    assert_eq!(state["sessions"], 2);
    f.commerce()
        .execute_batch("DROP TRIGGER interrupt")
        .unwrap();
    assert!(f.auth("token", true).unwrap().is_some());
    assert_eq!(f.state(), f.data["reference"]["state"]);
}
#[test]
fn missing_and_conflicting_receipts_cannot_finalize() {
    let f = Fixture::new("change");
    let sdk = f.sdk();
    let before = f.state();
    sdk.execute("UPDATE ubeeq_customer_password_effects SET payload=json_set(payload,'$.userId','other') WHERE kind='change'",[]).unwrap();
    assert_eq!(f.auth("token", true), Err(Error::PasswordRecoveryRequired));
    sdk.execute(
        "DELETE FROM ubeeq_customer_password_effects WHERE kind='change'",
        [],
    )
    .unwrap();
    assert_eq!(f.auth("token", true), Err(Error::PasswordRecoveryRequired));
    assert_eq!(f.state(), before);
    assert_eq!(before["phase"], json!("unknown"));
}

use ubeeq_commerce::member::session::credentials::{PasswordAuthority, RateKeys};
use ubeeq_local_commerce::PasswordAccounts;
const EMAIL: &str = "reader@example.invalid";
const NEW: &str = "synthetic fixture password 123";
impl Fixture {
    fn passwords<T>(
        &self,
        op: impl FnOnce(PasswordAccounts<'_, Identity<'_, Host<'_>>>) -> Result<T>,
    ) -> Result<T> {
        let sdk = self.sdk();
        let mut identity = Identity::new(&sdk, Host(&self.data["profile"], true))?;
        op(PasswordAccounts {
            db: &mut self.commerce(),
            deployment: "tenant",
            keys: SessionKeys {
                token: SECRET,
                encryption: SECRET,
            },
            authority: &mut identity,
            config: &Config::default(),
            rates: RateKeys::default(),
        })
    }
    fn login(&self, pass: &str) -> Result<V> {
        self.passwords(|accounts| {
            accounts.sign_in(" Reader@Example.invalid ", pass, OffsetDateTime::now_utc)
        })
    }
    fn update(&self, old: Option<&str>, next: &str) -> Result<V> {
        self.passwords(|accounts| {
            accounts.update(
                self.data["token"].as_str().unwrap(),
                old,
                next,
                OffsetDateTime::now_utc,
            )
        })
    }
    fn verify_node(&self, pass: &str) {
        use std::{io::Write, process::Stdio};
        let mut child = Command::new("node")
            .arg("tests/recovery.mjs")
            .arg(&self.dir)
            .arg("verify")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(pass.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(
            serde_json::from_slice::<V>(&output.stdout).unwrap(),
            json!({"accepted":true})
        );
    }
}

#[test]
fn password_setup_checks_freshness_and_node_reads_rust_scrypt() {
    let f = Fixture::new("fresh");
    assert_eq!(f.update(None, "short"), Err(Error::PasswordRequirements));
    let future = OffsetDateTime::now_utc() + time::Duration::minutes(16);
    assert_eq!(
        f.passwords(|accounts| accounts.update(
            f.data["token"].as_str().unwrap(),
            None,
            NEW,
            || future
        )),
        Err(Error::FreshSignInRequired)
    );
    let account = f.update(None, NEW).unwrap();
    assert_eq!(account["passwordSetupRequired"], false);
    assert_eq!(account["displayName"], "reader");
    assert_eq!(f.update(None, NEW), Err(Error::PasswordAlreadySet));
    f.verify_node(NEW);
    assert_eq!(f.login(NEW).unwrap()["account"], account);
    assert_eq!(f.state()["phase"], "complete");
    assert!(f.auth("other", true).unwrap().is_some());
}

#[test]
fn password_change_invalidates_old_sdk_and_commerce_sessions_and_proofs() {
    let f = Fixture::new("initial");
    let old = f.data["first"].as_str().unwrap();
    assert!(f.login(old).unwrap()["token"].is_string());
    let sdk = f.sdk();
    let mut identity = Identity::new(&sdk, Host(&f.data["profile"], true)).unwrap();
    let (_, proof) = identity.verify_password(EMAIL, old).unwrap();
    assert_eq!(f.update(Some("wrong"), NEW), Err(Error::InvalidCredentials));
    assert_eq!(f.update(Some(old), NEW).unwrap(), json!({"changed":true}));
    assert_eq!(
        identity.accept_password(proof, |_| -> Result<()> {
            panic!("stale password accepted")
        }),
        Err(Error::InvalidCredentials)
    );
    assert_eq!(f.state()["sessions"], 1);
    assert!(f.auth("token", true).unwrap().is_some());
    assert_eq!(f.auth("other", true), Ok(None));
    assert!(matches!(
        f.exchange("sdk"),
        Err(Error::AuthenticationRequired)
    ));
    assert_eq!(f.login(old), Err(Error::InvalidCredentials));
    f.verify_node(NEW);
    assert!(f.login(NEW).unwrap()["token"].is_string());
}

#[test]
fn password_rate_window_persists_and_resets() {
    let f = Fixture::new("fresh");
    let now = OffsetDateTime::now_utc();
    let attempt = |at| f.passwords(|accounts| accounts.sign_in("invalid", "wrong", || at));
    for _ in 0..5 {
        assert_eq!(attempt(now), Err(Error::InvalidCredentials))
    }
    assert_eq!(attempt(now), Err(Error::RateLimited));
    assert_eq!(
        attempt(now + time::Duration::minutes(15)),
        Err(Error::InvalidCredentials)
    );
}

#[test]
fn password_receipt_failure_rolls_back_sdk_and_permits_a_new_operation() {
    let f = Fixture::new("fresh");
    let db = f.sdk();
    db.execute_batch(
        "CREATE TRIGGER reject_receipt BEFORE INSERT ON ubeeq_customer_password_effects
        BEGIN SELECT RAISE(ABORT,'receipt unavailable'); END;",
    )
    .unwrap();
    assert_eq!(f.update(None, NEW), Err(Error::Storage));
    assert_eq!(f.state()["phase"], "prepared");
    let state: String = db
        .query_row(
            "SELECT customer_password_state FROM ubeeq_accounts",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "unset");
    assert_eq!(f.auth("token", false), Err(Error::AccountUnavailable));
    assert_eq!(f.state()["phase"], "prepared");
    assert!(f.auth("token", true).unwrap().is_some());
    assert_eq!(f.state()["phase"], "not_applied");
    db.execute_batch("DROP TRIGGER reject_receipt").unwrap();
    assert!(f.update(None, NEW).is_ok());
    f.verify_node(NEW);
}

#[test]
fn account_requests_reject_missing_current_and_return_only_customer_fields() {
    use ubeeq_commerce::member::session::AccountRequest::*;
    let f = Fixture::new("fresh");
    let credential = f.data["token"].as_str().unwrap();
    let call = |request| {
        f.passwords(|api| api.handle(request, "login_transport", OffsetDateTime::now_utc))
    };
    assert_eq!(
        call(ChangePassword {
            credential,
            current: None,
            next: Some(NEW)
        }),
        Err(Error::PasswordRequirements)
    );
    assert_eq!(
        call(ChangePassword {
            credential: "",
            current: None,
            next: Some(NEW)
        }),
        Err(Error::AuthenticationRequired)
    );
    let mut expected = json!({"userId":f.data["profile"]["userId"],"username":"reader","displayName":"reader","email":EMAIL,"passwordSetupRequired":true});
    assert_eq!(call(Read { credential }).unwrap(), expected);
    expected["passwordSetupRequired"] = json!(false);
    assert_eq!(
        call(SetPassword {
            credential,
            password: Some(NEW)
        })
        .unwrap(),
        expected
    );
    let login = call(SignIn {
        source: "192.0.2.1",
        email: Some(EMAIL),
        password: Some(NEW),
    })
    .unwrap();
    assert_eq!(login["account"], expected);
    let changed = "second synthetic password";
    assert_eq!(
        call(ChangePassword {
            credential,
            current: Some(NEW),
            next: Some(changed)
        })
        .unwrap(),
        json!({"changed":true})
    );
    assert_eq!(
        call(Read {
            credential: login["token"].as_str().unwrap()
        }),
        Err(Error::AuthenticationRequired)
    );
    for _ in 0..2 {
        assert_eq!(
            call(SignOut { credential }).unwrap(),
            json!({"signedOut":true})
        );
    }
    assert_eq!(
        call(Read { credential }),
        Err(Error::AuthenticationRequired)
    );
}

#[test]
fn source_rate_is_durable_even_when_no_email_was_supplied() {
    use ubeeq_commerce::member::session::AccountRequest::SignIn;
    let f = Fixture::new("fresh");
    let now = OffsetDateTime::now_utc();
    let call = |source, at| {
        f.passwords(|api| {
            api.handle(
                SignIn {
                    source,
                    email: None,
                    password: None,
                },
                "login_transport",
                || at,
            )
        })
    };
    for _ in 0..30 {
        assert_eq!(call("192.0.2.1", now), Err(Error::InvalidCredentials));
    }
    assert_eq!(call("192.0.2.1", now), Err(Error::RateLimited));
    assert_eq!(call("192.0.2.2", now), Err(Error::InvalidCredentials));
    assert_eq!(
        call("192.0.2.1", now + time::Duration::minutes(1)),
        Err(Error::InvalidCredentials)
    );
}
