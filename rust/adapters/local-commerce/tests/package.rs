#![cfg(feature = "access")]
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::cell::Cell;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use time::OffsetDateTime;
use ubeeq_commerce::{
    Error, Result, Transaction,
    member::Repository,
    package::{Host, run_next},
};
use ubeeq_local_commerce::{Local, encrypted_transaction};

const START: i64 = 1706704496789;

struct Repo(Connection);
impl Repository for Repo {
    type Tx<'a> = Local<'a>;
    fn transaction<T>(&mut self, f: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        encrypted_transaction(&mut self.0, "tenant", &"x".repeat(32), f)
    }
}
impl Repo {
    fn rows(&mut self) -> V {
        self.transaction(|tx| {
            let mut rows = json!({});
            for kind in ["package", "job", "asset", "offer", "audit"] {
                rows[kind] = json!(tx.list(kind)?);
            }
            Ok(rows)
        })
        .unwrap()
    }
    fn change(&mut self, kind: &str, match_field: &str, value: &str, f: impl FnOnce(&mut V)) {
        self.transaction(|tx| {
            let mut row = tx
                .list(kind)?
                .into_iter()
                .find(|row| row[match_field] == value)
                .unwrap();
            f(&mut row);
            tx.update(kind, &row)
        })
        .unwrap()
    }
}

struct Fixtures {
    root: PathBuf,
    oracle: V,
}
impl Fixtures {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "commerce-packages-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let output = std::process::Command::new("node")
            .arg("tests/package.mjs")
            .arg(&root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let oracle = serde_json::from_slice(&output.stdout).unwrap();
        Self { root, oracle }
    }
    fn open(&self, name: &str, source: &str, limit: u64) -> (Repo, Storage) {
        let path = self.root.join(format!("{name}.sqlite"));
        if name != source {
            std::fs::copy(self.root.join(format!("{source}.sqlite")), &path).unwrap();
        }
        (
            open(&path),
            Storage {
                path,
                limit,
                mode: name.to_owned(),
                clock: Rc::new(Cell::new(START)),
                sources: self.oracle["sources"].clone(),
                checks: 0,
                reads: Vec::new(),
                saved: None,
                writes: 0,
                locked: Rc::new(Cell::new(false)),
            },
        )
    }
}
impl Drop for Fixtures {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).unwrap()
    }
}

fn open(path: &Path) -> Repo {
    Repo(Connection::open(path).unwrap())
}
struct Guard(Rc<Cell<bool>>);
impl Drop for Guard {
    fn drop(&mut self) {
        assert!(self.0.replace(false));
    }
}
struct Storage {
    path: PathBuf,
    mode: String,
    limit: u64,
    clock: Rc<Cell<i64>>,
    sources: V,
    checks: usize,
    reads: Vec<String>,
    saved: Option<String>,
    writes: usize,
    locked: Rc<Cell<bool>>,
}
impl Host for Storage {
    type Guard = Guard;
    type Spool = Cursor<Vec<u8>>;
    fn lock(&mut self, job: &V) -> Result<Guard> {
        assert_eq!(job["ownerId"], "writer");
        assert_eq!(job["deploymentId"], "tenant");
        if self.mode == "lock" {
            return Err(Error::StaleRevision);
        }
        assert!(!self.locked.replace(true));
        Ok(Guard(self.locked.clone()))
    }
    fn check(&mut self, _job: &V, files: &[V]) -> Result<()> {
        assert!(self.locked.get());
        assert!(
            files
                .iter()
                .all(|file| file["ownerId"] == "writer" && file["state"] == "available")
        );
        self.checks += 1;
        if self.mode == format!("denied-{}", self.checks) {
            return Err(Error::ImageUnavailable);
        }
        if self.checks == 2 {
            match self.mode.as_str() {
                "changed" => {
                    open(&self.path).change("asset", "id", "m", |a| a["label"] = json!("different"))
                }
                "expired-before" => self.clock.set(START + 300000),
                "quota-before" => self.limit = 1,
                _ => {}
            }
        }
        Ok(())
    }
    fn spool(&mut self) -> Result<Self::Spool> {
        Ok(Cursor::default())
    }
    fn limit(&self) -> Result<u64> {
        Ok(self.limit)
    }
    fn copy_source(&mut self, asset: &V, to: &mut dyn Write) -> Result<()> {
        assert!(self.locked.get());
        let id = asset["id"].as_str().unwrap();
        self.reads.push(id.to_owned());
        let mut bytes = STANDARD.decode(self.sources[id].as_str().unwrap()).unwrap();
        if id == "a" {
            match self.mode.as_str() {
                "storage" => return Err(Error::Storage),
                "short" => {
                    bytes.pop();
                }
                "large" => bytes.extend_from_within(..),
                "corrupt" => bytes.fill(0),
                "retry" if self.clock.get() == START => bytes.fill(0),
                _ => (),
            }
        }
        for piece in bytes.chunks(3) {
            to.write_all(piece).map_err(|_| Error::Storage)?;
        }
        Ok(())
    }
    fn put_once(&mut self, object: &V, bytes: Self::Spool) -> Result<String> {
        assert!(self.locked.get());
        assert_eq!(bytes.position(), 0);
        let mut repo = open(&self.path);
        let rows = repo.rows();
        let output = archive(&rows);
        assert_ne!(output["state"], "available");
        assert_eq!(output["objectId"], "");
        assert_eq!(output["byteLength"], object["byteLength"]);
        assert_eq!(output["checksum"], object["checksum"]);
        assert_eq!(output["byteLength"], bytes.get_ref().len());
        let new = STANDARD.encode(bytes.get_ref());
        if let Some(saved) = &self.saved {
            assert_eq!(saved, &new);
            return Ok("stored-1".into());
        }
        self.saved = Some(new);
        self.writes += 1;
        match self.mode.as_str() {
            "changed-on-error" => {
                repo.change("asset", "contentType", "application/zip", |a| {
                    a["checksum"] = json!("a".repeat(64))
                });
                return Err(Error::Storage);
            }
            "lost" => return Err(Error::Storage),
            "invalid-version" => return Ok("null".into()),
            "expired-after" => self.clock.set(START + 300000),
            "reclaimed" => repo.change("job", "kind", "package", |j| {
                j["leaseId"] = json!("other-lease")
            }),
            "replaced" => repo.change("asset", "id", "a", |a| a["state"] = json!("unavailable")),
            "edition" => repo.change("offer", "id", "version-1", |o| {
                o["title"] = json!("changed")
            }),
            "quota-after" => self.limit = 1,
            _ => (),
        }
        Ok("stored-1".into())
    }
}
impl Storage {
    fn tick(&mut self, repo: &mut impl Repository) -> Result<Option<String>> {
        let clock = self.clock.clone();
        let result = run_next(repo, self, "local", || {
            OffsetDateTime::from_unix_timestamp_nanos(i128::from(clock.get()) * 1_000_000).unwrap()
        });
        assert!(!self.locked.get());
        result
    }
}
fn archive(rows: &V) -> &V {
    rows["asset"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["contentType"] == "application/zip")
        .unwrap()
}
fn package_job(rows: &V) -> &V {
    rows["job"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "package")
        .unwrap()
}
fn canonical(mut rows: V) -> V {
    for job in rows["job"].as_array_mut().unwrap() {
        if let Some(lease) = job["leaseId"]
            .as_str()
            .and_then(|s| s.strip_prefix("local:"))
        {
            assert_eq!(lease.len(), 36);
            job["leaseId"] = json!("local:<uuid>");
        }
    }
    rows
}

#[test]
fn compare_commerce_service_and_sqlite_after_every_tick() {
    let fixtures = Fixtures::new();
    let cases = fixtures.oracle["rows"].as_array().unwrap();
    assert_eq!(cases.len(), 23);
    let mut turns = 0;
    for case in cases {
        let name = case["mode"].as_str().unwrap();
        let (mut repo, mut host) = fixtures.open(name, name, case["limit"].as_u64().unwrap());
        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            turns += 1;
            if index == 1 && name == "retry" {
                repo.change("job", "kind", "creator_notice", |j| {
                    j["state"] = json!("done")
                });
            }
            if index == 1 && name == "replay" {
                repo.change("job", "kind", "package", |j| j["state"] = json!("pending"));
            }
            host.clock.set(step["time"].as_i64().unwrap());
            let id = host.tick(&mut repo).unwrap();
            assert_eq!(json!(id), step["job"], "{name} turn {index}");
            assert_eq!(json!(host.reads), step["reads"], "{name} source order");
            assert_eq!(json!(host.saved), step["saved"], "{name} archive bytes");
            assert_eq!(
                canonical(repo.rows()),
                canonical(step["records"].clone()),
                "{name} turn {index}"
            );
        }
    }
    assert_eq!(turns, 27);
}

#[test]
fn stale_or_rejected_authority_cannot_commit_a_download() {
    let fixtures = Fixtures::new();
    for name in [
        "lock",
        "expired-before",
        "changed",
        "quota-before",
        "expired-after",
        "quota-after",
        "reclaimed",
        "replaced",
        "edition",
        "denied-1",
        "denied-2",
        "denied-3",
    ] {
        let (mut repo, mut host) = fixtures.open(name, "success", 1_000_000);
        let outcome = host.tick(&mut repo);
        if name.starts_with("denied") {
            assert!(outcome.unwrap().is_some());
        } else {
            assert_eq!(outcome, Err(Error::StaleRevision), "{name}");
        }
        let rows = repo.rows();
        assert_ne!(rows["package"][0]["state"], "ready", "{name}");
        assert_ne!(archive(&rows)["state"], "available", "{name}");
        assert_ne!(package_job(&rows)["state"], "done", "{name}");
        let after = matches!(
            name,
            "expired-after" | "quota-after" | "reclaimed" | "replaced" | "edition" | "denied-3"
        );
        assert_eq!(host.writes, usize::from(after), "{name}");
        assert_eq!(
            archive(&rows)["byteLength"].as_u64().unwrap() > 0,
            after,
            "{name}"
        );
        if name == "reclaimed" {
            assert_eq!(package_job(&rows)["leaseId"], "other-lease");
        }
    }
}

#[test]
fn uncertain_put_retains_capacity_and_reconciles_without_another_write() {
    let fixtures = Fixtures::new();
    for name in ["lost", "invalid-version", "expired-after"] {
        let (mut repo, mut host) = fixtures.open(
            name,
            "exact",
            fixtures.oracle["rows"][2]["limit"].as_u64().unwrap(),
        );
        let outcome = host.tick(&mut repo);
        if name == "expired-after" {
            assert_eq!(outcome, Err(Error::StaleRevision));
        } else {
            assert!(outcome.unwrap().is_some());
        }
        let before = repo.rows();
        assert_eq!(host.writes, 1);
        assert_ne!(archive(&before)["byteLength"], 0);
        assert_eq!(archive(&before)["objectId"], "");
        host.clock.set(START + 301000);
        assert!(host.tick(&mut repo).unwrap().is_some());
        let after = repo.rows();
        assert_eq!(
            archive(&after)["byteLength"],
            archive(&before)["byteLength"]
        );
        assert_eq!(archive(&after)["checksum"], archive(&before)["checksum"]);
        assert_eq!(after["package"][0]["state"], "ready");
        assert_eq!(package_job(&after)["attempts"], 2);
        assert_eq!(host.writes, 1);
    }
}

/// Fail the final transaction on either side of the database commit.
struct Commit<'a> {
    db: &'a mut Repo,
    after: bool,
}
impl Repository for Commit<'_> {
    type Tx<'a> = Local<'a>;
    fn transaction<T>(&mut self, f: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        let mut completed = false;
        let value = self.db.transaction(|tx| {
            let value = f(tx)?;
            completed = tx.list("package")?[0]["state"] == "ready";
            if completed && !self.after {
                return Err(Error::Storage);
            }
            Ok(value)
        })?;
        if completed {
            return Err(Error::Storage);
        }
        Ok(value)
    }
}

#[test]
fn commit_failures_are_atomic_and_replay_from_persistent_state() {
    let fixtures = Fixtures::new();
    for after in [false, true] {
        let (mut repo, mut host) =
            fixtures.open(if after { "post" } else { "pre" }, "success", 1_000_000);
        assert_eq!(
            host.tick(&mut Commit {
                db: &mut repo,
                after
            }),
            Err(Error::Storage)
        );
        let rows = repo.rows();
        assert_eq!(package_job(&rows)["state"] == "done", after);
        assert_eq!(rows["package"][0]["state"] == "ready", after);
        assert_eq!(archive(&rows)["state"] == "available", after);
        assert_ne!(archive(&rows)["byteLength"], 0);
        drop(repo);
        let mut fresh = open(&host.path);
        host.clock.set(START + 300000);
        assert_eq!(host.tick(&mut fresh).unwrap().is_some(), !after);
        assert_eq!(host.writes, 1);
        assert_eq!(archive(&fresh.rows())["state"], "available");
    }
}

#[test]
fn reservation_drift_and_malformed_targets_do_not_authorize_replacement() {
    let fixtures = Fixtures::new();
    for name in [
        "changed-on-error",
        "new-digest",
        "wrong-output",
        "wrong-offer",
        "wrong-job",
        "wrong-scope",
        "duplicate",
        "unsafe",
    ] {
        let (mut repo, mut host) = fixtures.open(name, "success", 1_000_000);
        match name {
            "changed-on-error" => {}
            "new-digest" => {
                host.mode = "lost".to_owned();
                host.tick(&mut repo).unwrap();
                host.clock.set(START + 301000);
                repo.change("asset", "id", "a", |row| {
                    row["label"] = json!("sample // 02")
                });
            }
            "wrong-output" => repo.change("package", "state", "preparing", |p| {
                p["assetId"] = json!("a")
            }),
            "wrong-offer" => repo.change("package", "state", "preparing", |p| {
                p["offerVersionId"] = json!("other")
            }),
            "wrong-job" => repo.change("job", "kind", "package", |j| j["referenceId"] = json!("a")),
            "wrong-scope" => repo.change("asset", "contentType", "application/zip", |a| {
                a["publicPreview"] = json!(true)
            }),
            "duplicate" => repo.change("offer", "id", "version-1", |offer| {
                offer["files"] = json!(["a", "a"])
            }),
            "unsafe" => {
                repo.transaction(|tx| {
                    let mut a = tx.get("asset", "a")?.unwrap();
                    a["id"] = json!("../a");
                    tx.insert("asset", &a, None)
                })
                .unwrap();
                repo.change("offer", "id", "version-1", |offer| {
                    offer["files"] = json!(["../a"])
                });
            }
            _ => unreachable!(),
        }
        let result = host.tick(&mut repo);
        let rows = repo.rows();
        let prior = matches!(name, "changed-on-error" | "new-digest");
        if prior {
            assert_eq!(result, Err(Error::StaleRevision));
            assert_ne!(archive(&rows)["byteLength"], 0);
        } else if matches!(name, "duplicate" | "unsafe") {
            assert!(result.unwrap().is_some());
            assert_eq!(package_job(&rows)["state"], "failed");
        } else {
            assert_eq!(result, Err(Error::ForeignScope));
        }
        assert_eq!(host.writes, usize::from(prior), "{name}");
        assert!(prior || host.reads.is_empty());
        assert_ne!(archive(&rows)["state"], "available");
        assert_ne!(rows["package"][0]["state"], "ready");
    }
}
