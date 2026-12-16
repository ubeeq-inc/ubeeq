#![cfg(feature = "access")]
use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::path::PathBuf;
use time::{Duration, OffsetDateTime};
use ubeeq_commerce::{Error, Transaction, queue::maintenance::schedule};
use ubeeq_local_commerce::encrypted_transaction;
struct Cases(PathBuf, Vec<V>);
impl Cases {
    fn from_node() -> Self {
        let root = std::env::temp_dir().join(format!(
            "commerce-maintenance-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let output = std::process::Command::new("node")
            .arg("tests/maintenance.mjs")
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Self(root, serde_json::from_slice(&output.stdout).unwrap())
    }
    fn open(&self, name: &str) -> Connection {
        Connection::open(self.0.join(format!("{name}.sqlite"))).unwrap()
    }
}
impl Drop for Cases {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn start() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1773483630).unwrap()
}

fn normalize(kind: &str, rows: &mut [V]) {
    for row in &mut *rows {
        if kind == "audit"
            || (kind == "job" && row["kind"] == "discord" && row["referenceId"] == "expired")
        {
            let id = row["id"].as_str().unwrap();
            assert_eq!(id.len(), 36);
            assert_eq!(
                id.split('-').map(str::len).collect::<Vec<_>>(),
                [8, 4, 4, 4, 12]
            );
            row["id"] = json!("<uuid>");
        }
    }
    rows.sort_by_cached_key(|r| {
        json!([r["id"], r["ownerId"], r["environment"], r["createdAt"]]).to_string()
    });
}

#[test]
fn compare_scheduled_records_at_expiry_replay_and_window_boundaries() {
    let cases = Cases::from_node();
    for case in &cases.1 {
        let name = case["name"].as_str().unwrap();
        let mut db = cases.open(name);
        let key = "x".repeat(32);
        let historical =
            encrypted_transaction(&mut db, "tenant", &key, |tx| tx.get("audit", "historical"))
                .unwrap();
        let steps = case["steps"].as_array().unwrap();
        for step in steps {
            let now = start() + Duration::milliseconds(step["delta"].as_i64().unwrap());
            encrypted_transaction(&mut db, "tenant", &key, |tx| schedule(tx, now, true))
                .unwrap_or_else(|e| panic!("{name} {now} {e:?}"));
            encrypted_transaction(&mut db, "tenant", &key, |tx| {
                for (kind, expected) in step["state"].as_object().unwrap() {
                    let mut expected = expected.as_array().unwrap().clone();
                    let mut actual = tx.list(kind)?;
                    if kind == "audit" && name == "expiry" {
                        // Deliberately retain append-only evidence past the old purge date.
                        assert!(expected.is_empty());
                        assert_eq!(actual, [historical.as_ref().unwrap().clone()]);
                        continue;
                    }
                    normalize(kind, &mut actual);
                    normalize(kind, &mut expected);
                    assert_eq!(actual.len(), expected.len(), "{name} {now} {kind}");
                    for (a, b) in actual.iter().zip(&expected) {
                        assert_eq!(a, b, "{name} {now} {kind}");
                    }
                }
                Ok(())
            })
            .unwrap();
        }
    }
}

#[test]
fn a_failed_commit_preserves_all_rows_and_disabled_roles_are_untouched() {
    let cases = Cases::from_node();
    let key = "x".repeat(32);
    for case in &cases.1 {
        let name = case["name"].as_str().unwrap();
        let mut db = cases.open(name);
        let snapshot = |db: &mut Connection| {
            encrypted_transaction(db, "tenant", &key, |tx| {
                case["steps"][0]["state"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(|kind| tx.list(kind))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
        };
        let before = snapshot(&mut db);
        let result: Result<(), _> = encrypted_transaction(&mut db, "tenant", &key, |tx| {
            schedule(tx, start(), true)?;
            Err(Error::Storage)
        });
        assert!(matches!(result, Err(Error::Storage)));
        assert_eq!(snapshot(&mut db), before);
        if name == "roles" {
            encrypted_transaction(&mut db, "tenant", &key, |tx| schedule(tx, start(), false))
                .unwrap();
            assert_eq!(snapshot(&mut db), before);
        }
    }
}
