use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::{path::PathBuf, process::Command};
use time::OffsetDateTime;
use ubeeq_commerce::{
    Error, Result,
    member::{Authority, Config},
};
use ubeeq_local_commerce::resolve_member;

const SECRET: &str = "synthetic-member-fixture-for-local-tests";
fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap()
}

fn node(mode: &str, path: Option<&PathBuf>) -> V {
    let mut command = Command::new("node");
    command.arg("tests/members.mjs").arg(mode);
    if let Some(path) = path {
        command.arg(path);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
struct Fixture {
    path: PathBuf,
    data: V,
}
impl Fixture {
    fn new(mode: &str) -> Self {
        let data = node(mode, None);
        let path = PathBuf::from(data["file"].as_str().unwrap());
        Self { data, path }
    }
    fn read(&self) -> V {
        node("inspect", Some(&self.path))
    }
    fn identity(&self) -> Identity {
        Identity {
            subject: self.data["subject"].clone(),
            profile: self.data["initial"].get("profile").cloned(),
            fail: false,
            reads: 0,
            change: false,
            creates: 0,
        }
    }
    fn open(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(self.path.parent().unwrap());
    }
}

struct Identity {
    subject: V,
    profile: Option<V>,
    fail: bool,
    reads: usize,
    change: bool,
    creates: usize,
}
impl Authority for Identity {
    fn account(&mut self, user: &str) -> Result<Option<V>> {
        Ok(Some(json!({"subjectId":user,"status":"active"})))
    }
    fn subject(&mut self, _: &str) -> Result<Option<V>> {
        self.reads += 1;
        if self.change && self.reads > 1 {
            return Ok(None);
        }
        Ok(Some(self.subject.clone()))
    }
    fn profile(&mut self, _: &str) -> Result<Option<V>> {
        Ok(self.profile.clone())
    }
    fn create_profile_if_absent(&mut self, p: &V) -> Result<V> {
        self.creates += 1;
        if self.fail {
            return Err(Error::Storage);
        }
        Ok(self.profile.get_or_insert_with(|| p.clone()).clone())
    }
}
fn normalized(mut members: V) -> V {
    for row in members.as_array_mut().unwrap() {
        if let Some(state) = row.get_mut("customerAccountLifecycle") {
            let id = &mut state["profileBirth"]["id"];
            assert_eq!(id.as_str().unwrap().len(), 36);
            *id = json!("generated");
        }
    }
    members
}
#[test]
fn account_service_and_encrypted_storage_match_node() {
    for mode in [
        "new",
        "custom",
        "unverified",
        "duplicate",
        "pending",
        "existing",
        "legacy",
        "lost",
        "malformed",
    ] {
        let f = Fixture::new(mode);
        let expected = &f.data["expected"];
        let mut id = f.identity();
        let config = if mode == "custom" {
            Config {
                owner: "members",
                prefix: "reader-",
                namespace: "reader:",
                provider: "cognito",
            }
        } else {
            Config::default()
        };
        for _ in 0..2 {
            let result = match resolve_member(
                &mut f.open(),
                "tenant",
                SECRET,
                &mut id,
                &config,
                "user",
                now,
            ) {
                Ok(v) => v,
                Err(Error::IdentityConflict) => "account_identity_conflict".into(),
                Err(Error::AccountUnavailable) => "account_unavailable".into(),
                Err(e) => panic!("{mode}: {e:?}"),
            };
            assert_eq!(expected["result"], result, "{mode}");
        }
        assert_eq!(id.profile.as_ref(), expected.get("profile"), "{mode}");
        assert_eq!(
            id.creates,
            usize::from(matches!(mode, "new" | "custom" | "pending")),
            "{mode}"
        );
        let actual = f.read();
        assert_eq!(actual["customers"], expected["customers"], "{mode}");
        assert_eq!(
            normalized(actual["members"].clone()),
            normalized(expected["members"].clone()),
            "{mode}"
        );
        let count:i64=f.open().query_row("SELECT COUNT(*) FROM commerce_records WHERE kind='memberAccount' AND (json_extract(payload,'$.encryptedMemberAccount') IS NULL OR instr(payload,'@example.invalid')>0)",[],|row|row.get(0)).unwrap();
        assert_eq!(count, 0);
    }
}

#[test]
fn interruption_and_revocation_keep_one_recoverable_intent() {
    for revoked in [false, true] {
        let f = Fixture::new("new");
        let mut id = f.identity();
        id.fail = !revoked;
        id.change = revoked;
        let config = Config::default();
        let first = resolve_member(
            &mut f.open(),
            "tenant",
            SECRET,
            &mut id,
            &config,
            "user",
            now,
        );
        assert_eq!(
            first,
            Err(if revoked {
                Error::AccountInactive
            } else {
                Error::Storage
            })
        );
        let pending = f.read();
        let birth = &pending["members"][0]["customerAccountLifecycle"]["profileBirth"];
        assert_eq!(birth["phase"], "pending");
        assert!(pending["customers"][0].get("accountUserId").is_none());
        id.fail = false;
        id.change = false;
        assert_eq!(
            resolve_member(
                &mut f.open(),
                "tenant",
                SECRET,
                &mut id,
                &config,
                "user",
                now
            )
            .unwrap(),
            "previous"
        );
        let committed = f.read();
        assert_eq!(committed["members"].as_array().unwrap().len(), 1);
        let saved = &committed["members"][0]["customerAccountLifecycle"]["profileBirth"];
        assert_eq!(saved["id"], birth["id"]);
        assert_eq!(saved["phase"], "committed");
    }
}

#[test]
fn invalid_key_and_inactive_profiles_never_create_or_attach() {
    let f = Fixture::new("pending");
    let mut id = f.identity();
    let before = f.read();
    assert_eq!(
        resolve_member(
            &mut f.open(),
            "tenant",
            "different-synthetic-fixture-key-for-local-tests",
            &mut id,
            &Config::default(),
            "user",
            now
        ),
        Err(Error::Storage)
    );
    id.profile = Some(json!({"userId":"user","username":"reader","status":"inactive"}));
    assert_eq!(
        resolve_member(
            &mut f.open(),
            "tenant",
            SECRET,
            &mut id,
            &Config::default(),
            "user",
            now
        ),
        Err(Error::AccountInactive)
    );
    assert_eq!(id.creates, 0);
    assert_eq!(before, f.read());
}

use ubeeq_local_commerce::{customer_subject, resolve_auth, revoke_session};

struct Provider<'a> {
    identity: Identity,
    ordinary: bool,
    setup: bool,
    revoke: Option<(&'a PathBuf, &'a str)>,
}
impl Authority for Provider<'_> {
    fn account(&mut self, user: &str) -> Result<Option<V>> {
        self.identity.account(user)
    }
    fn subject(&mut self, user: &str) -> Result<Option<V>> {
        self.identity.subject(user)
    }
    fn profile(&mut self, user: &str) -> Result<Option<V>> {
        if let Some((path, credential)) = self.revoke.take() {
            revoke_session(&mut Connection::open(path).unwrap(), "tenant", credential)?;
        }
        self.identity.profile(user)
    }
    fn create_profile_if_absent(&mut self, _: &V) -> Result<V> {
        panic!("session must never provision")
    }
}
impl ubeeq_commerce::member::session::SessionAuthority for Provider<'_> {
    fn ordinary_customer(&mut self, _: &str) -> Result<bool> {
        Ok(self.ordinary)
    }
    fn current_identity(&mut self, user: &str) -> Result<Option<V>> {
        Ok(Some(
            json!({"account":{"subjectId":user,"status":"active"},"userId":user,"accountScope":"customer_account","provider":"local","email":"reader@example.invalid","emailVerified":true,"standardSignInRequired":false,"passwordSetupRequired":self.setup}),
        ))
    }
}
fn auth(db: &mut Connection, provider: &mut Provider<'_>, token: &str) -> Result<Option<V>> {
    resolve_auth(
        db,
        "tenant",
        SECRET,
        provider,
        &Config::default(),
        token,
        now,
    )
}

#[test]
fn session_from_node_matches_subject_and_restricts_roles() {
    let f = Fixture::new("session");
    let mut db = f.open();
    let data = &f.data["initial"];
    let token = data["token"].as_str().unwrap();
    let mut p = Provider {
        identity: f.identity(),
        ordinary: true,
        setup: false,
        revoke: None,
    };
    for bad in [
        format!("{token}.extra"),
        format!("{token}."),
        format!("{token}x"),
        "x".repeat(1001),
        " .a".into(),
    ] {
        assert_eq!(auth(&mut db, &mut p, &bad), Ok(None));
        revoke_session(&mut db, "tenant", &bad).unwrap();
    }
    assert_eq!(p.identity.reads, 0);
    assert_eq!(customer_subject(&mut db, "other", token, now), Ok(None));
    assert_eq!(
        customer_subject(&mut db, "tenant", token, now)
            .unwrap()
            .as_deref(),
        data["id"].as_str()
    );
    let subject = auth(&mut db, &mut p, token).unwrap().unwrap();
    assert_eq!(subject, data["auth"]);
    assert_eq!(subject["roles"], json!([]));
    assert_eq!(subject["scopes"], json!(["commerce.customer"]));
    assert_eq!(
        customer_subject(&mut db, "tenant", token, || now() + time::Duration::days(1)),
        Ok(None)
    );
    revoke_session(&mut db, "tenant", token).unwrap();
    revoke_session(&mut db, "tenant", token).unwrap();
    assert_eq!(auth(&mut db, &mut p, token), Ok(None));
}

#[test]
fn session_rechecks_current_identity_profile_and_concurrent_revocation() {
    let f = Fixture::new("session");
    let mut db = f.open();
    let token = f.data["initial"]["token"].as_str().unwrap();
    let mut p = Provider {
        identity: f.identity(),
        ordinary: false,
        setup: false,
        revoke: None,
    };
    assert_eq!(
        auth(&mut db, &mut p, token),
        Err(Error::StandardSignInRequired)
    );
    p.ordinary = true;
    p.setup = true;
    assert_eq!(
        auth(&mut db, &mut p, token),
        Err(Error::PasswordRecoveryRequired)
    );
    p.setup = false;
    p.identity.profile = None;
    assert_eq!(auth(&mut db, &mut p, token), Err(Error::AccountUnavailable));
    p.identity = f.identity();
    p.identity.change = true;
    assert_eq!(auth(&mut db, &mut p, token), Err(Error::AccountInactive));
    p.identity = f.identity();
    p.revoke = Some((&f.path, token));
    assert_eq!(auth(&mut db, &mut p, token), Ok(None));
    assert!(p.revoke.is_none());
}

#[test]
fn session_rejects_reassigned_erased_and_expired_customers() {
    let f = Fixture::new("session");
    let mut db = f.open();
    let token = f.data["initial"]["token"].as_str().unwrap();
    let mut p = Provider {
        identity: f.identity(),
        ordinary: true,
        setup: false,
        revoke: None,
    };
    let first = std::cell::Cell::new(true);
    assert_eq!(
        resolve_auth(
            &mut db,
            "tenant",
            SECRET,
            &mut p,
            &Config::default(),
            token,
            || if first.replace(false) {
                now()
            } else {
                now() + time::Duration::days(1)
            }
        ),
        Ok(None)
    );
    db.execute("UPDATE commerce_records SET payload=json_set(payload,'$.accountUserId','different') WHERE kind='customer'",[]).unwrap();
    assert_eq!(auth(&mut db, &mut p, token), Ok(None));
    db.execute("UPDATE commerce_records SET payload=json_set(payload,'$.subjectId','erased','$.erasedAt','2024-01-31T12:34:56Z') WHERE kind='customer'",[]).unwrap();
    assert_eq!(customer_subject(&mut db, "tenant", token, now), Ok(None));
    db.execute("UPDATE commerce_records SET payload=json_set(payload,'$.ownerId','another'),owner='another' WHERE kind='session'",[]).unwrap();
    assert_eq!(auth(&mut db, &mut p, token), Err(Error::ForeignScope));
}

use ubeeq_commerce::member::session::{LocalAuthority, Proof};
use ubeeq_local_commerce::{SessionKeys, issue_local_session};
impl LocalAuthority for Provider<'_> {
    fn verify_session(&mut self, _: &str) -> Result<Proof> {
        Ok(Proof {
            user: "user".into(),
            expires_at: now() + time::Duration::hours(1),
        })
    }
    fn with_verified_session<T>(
        &mut self,
        credential: &str,
        accept: impl FnOnce(&mut Self, Proof) -> Result<T>,
    ) -> Result<T> {
        let mut proof = self.verify_session(credential)?;
        match credential {
            "expired" => proof.expires_at = now(),
            "changed" => proof.user = "other".into(),
            "verified" => {}
            _ => return Err(Error::AuthenticationRequired),
        }
        accept(self, proof)
    }
}

#[test]
fn session_exchange_requires_fresh_proof_and_node_accepts_rust_signature() {
    use std::{io::Write, process::Stdio};
    let f = Fixture::new("session");
    let mut db = f.open();
    let mut p = Provider {
        identity: f.identity(),
        ordinary: true,
        setup: false,
        revoke: None,
    };
    let issue = |db: &mut Connection, p: &mut Provider<'_>, credential: &str| {
        issue_local_session(
            db,
            "tenant",
            SessionKeys {
                encryption: SECRET,
                token: SECRET,
            },
            p,
            &Config::default(),
            credential,
            now,
        )
    };
    let count = |db: &Connection| {
        db.query_row(
            "SELECT count(*) FROM commerce_records WHERE kind='session'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let before = count(&db);
    for bad in ["expired", "changed", "revoked"] {
        assert_eq!(
            issue(&mut db, &mut p, bad),
            Err(Error::AuthenticationRequired)
        );
        assert_eq!(count(&db), before);
    }
    let issued = issue(&mut db, &mut p, "verified").unwrap();
    assert_eq!(count(&db), before + 1);
    let token = issued["token"].as_str().unwrap();
    let mut child = Command::new("node")
        .args(["tests/members.mjs", "verify-issued"])
        .arg(&f.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(token.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let actual: V = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual,
        json!({"userId":"user","commerceSubjectId":"previous","assurance":"password","issuedAt":"2024-01-31T12:34:56.789Z","expiresAt":"2024-02-01T12:34:56.789Z"})
    );
    assert_eq!(actual["expiresAt"], issued["expiresAt"]);
    assert_eq!(
        auth(&mut db, &mut p, token).unwrap().unwrap(),
        f.data["initial"]["auth"]
    );
}
