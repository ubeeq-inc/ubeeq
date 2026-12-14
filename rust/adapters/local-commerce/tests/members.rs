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
