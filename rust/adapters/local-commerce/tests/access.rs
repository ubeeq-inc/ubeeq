use rusqlite::Connection;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command, thread};
use time::OffsetDateTime;
use ubeeq_commerce::Error;
use ubeeq_local_commerce::{attach_account_customer, my_access};
fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap()
}
struct Fixture {
    dir: PathBuf,
    expected: Value,
}
impl Fixture {
    fn new() -> Self {
        let output = Command::new("node")
            .arg("tests/reference.mjs")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected: Value = serde_json::from_slice(&output.stdout).unwrap();
        let dir = PathBuf::from(expected["dir"].as_str().unwrap());
        Self { dir, expected }
    }
    fn open(&self) -> Connection {
        Connection::open(self.dir.join("rust.sqlite")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for file in ["rust.sqlite", "node.sqlite"] {
            let _ = std::fs::remove_file(self.dir.join(file));
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}
fn records(db: &Connection) -> Vec<Value> {
    db.prepare("SELECT kind,payload FROM commerce_records ORDER BY kind,id")
        .unwrap()
        .query_map([], |r| {
            let row: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap();
            Ok(json!([r.get::<_, String>(0)?, row]))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
fn normalized(mut rows: Vec<Value>) -> Vec<Value> {
    for item in &mut rows {
        if item[0] == "audit" || item[1]["kind"] == "discord" {
            let id = item[1]["id"].as_str().unwrap();
            assert_eq!(id.len(), 36);
            item[1]["id"] = json!("generated");
        }
    }
    rows.sort_by_key(|r| (r[0].to_string(), r[1]["id"].to_string()));
    rows
}
#[test]
fn concurrent_claim_and_reopen_match_service() {
    let f = Fixture::new();
    let start = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let mut db = f.open();
                start.wait();
                assert_eq!(
                    my_access(&mut db, "tenant", "member", now).unwrap(),
                    f.expected["access"]
                );
            });
        }
    });
    let mut db = f.open();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now).unwrap(),
        f.expected["access"]
    );
    assert_eq!(
        my_access(&mut db, "tenant", "first-visit", now).unwrap(),
        json!({"entitlements":[],"assets":[]})
    );
    for email in ["New@Example.invalid", "new@example.invalid"] {
        attach_account_customer(&mut db, "tenant", "first-visit", "user", email, now).unwrap();
    }
    assert_eq!(
        attach_account_customer(
            &mut db,
            "tenant",
            "first-visit",
            "other",
            "different@example.invalid",
            now
        ),
        Err(Error::IdentityConflict)
    );
    assert_eq!(
        attach_account_customer(
            &mut db,
            "tenant",
            "first-visit",
            "user",
            "bad email@example.invalid",
            now
        ),
        Err(Error::InvalidEmail)
    );
    assert_eq!(
        normalized(records(&db)),
        normalized(f.expected["rows"].as_array().unwrap().clone())
    );
    let unique: Vec<Value> = db
        .prepare("SELECT kind,key,record_id FROM commerce_uniques ORDER BY key")
        .unwrap()
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ]))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(json!(unique), f.expected["unique"]);
}
#[test]
fn late_failure_rolls_back_all_effects() {
    let f = Fixture::new();
    let mut db = f.open();
    let before = records(&db);
    db.execute_batch("CREATE TRIGGER fail_claim BEFORE INSERT ON commerce_records WHEN NEW.kind='audit' BEGIN SELECT RAISE(ABORT,'fixture'); END").unwrap();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now),
        Err(Error::Storage)
    );
    assert_eq!(records(&db), before);
    db.execute_batch("DROP TRIGGER fail_claim").unwrap();
    assert_eq!(
        my_access(&mut db, "tenant", "member", now).unwrap(),
        f.expected["access"]
    );
}
#[test]
fn scope_errors_do_not_claim() {
    let f = Fixture::new();
    let mut db = f.open();
    assert_eq!(
        my_access(&mut db, "tenant", "", now),
        Err(Error::AuthenticationRequired)
    );
    assert_eq!(
        my_access(&mut db, "other", "member", now).unwrap(),
        json!({"entitlements":[],"assets":[]})
    );
    db.execute(
        "UPDATE commerce_records SET owner='unrelated' WHERE kind='offer' AND id='original'",
        [],
    )
    .unwrap();
    let before = records(&db);
    assert_eq!(
        my_access(&mut db, "tenant", "member", now),
        Err(Error::ForeignScope)
    );
    assert_eq!(records(&db), before);
}
