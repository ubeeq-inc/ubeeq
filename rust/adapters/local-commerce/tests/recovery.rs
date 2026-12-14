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
