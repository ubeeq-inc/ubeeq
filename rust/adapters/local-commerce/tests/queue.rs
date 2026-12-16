#![cfg(feature = "access")]
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::{cell::Cell, path::PathBuf};
use time::{Duration, OffsetDateTime};
use ubeeq_commerce::{
    Error, Result, Transaction,
    mail::{self, Outcome},
    member::Repository,
    queue::{self, Kind},
};
use ubeeq_local_commerce::{Local, encrypted_transaction};

const ORIGIN: &str = "https://shop.example.test";
struct Cases(PathBuf, Vec<V>);
impl Cases {
    fn from_node() -> Self {
        let root = std::env::temp_dir().join(format!(
            "commerce-delivery-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let output = std::process::Command::new("node")
            .arg("tests/queue.mjs")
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
    fn open(&self, name: &str) -> Repo {
        Repo(Connection::open(self.0.join(format!("{name}.sqlite"))).unwrap())
    }
}
impl Drop for Cases {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
struct Repo(Connection);
impl Repository for Repo {
    type Tx<'a> = Local<'a>;
    fn transaction<T>(&mut self, f: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        encrypted_transaction(&mut self.0, "tenant", &"x".repeat(32), f)
    }
}
impl Repo {
    fn job(&mut self) -> V {
        self.transaction(|tx| tx.get("job", "alert"))
            .unwrap()
            .unwrap()
    }
    fn support(&mut self, email: &str) {
        self.transaction(|tx| {
            let mut offer = tx.get("offer", "2")?.unwrap();
            offer["supportEmail"] = json!(email);
            tx.update("offer", &offer)
        })
        .unwrap()
    }
}

fn start() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1773483630).unwrap()
}
fn sign(data: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"synthetic fixture");
    URL_SAFE_NO_PAD.encode(hmac::sign(&key, data).as_ref())
}
fn canonical(mut jobs: V) -> V {
    for row in jobs.as_array_mut().unwrap() {
        if row["leaseId"]
            .as_str()
            .is_some_and(|s| s.starts_with("worker:"))
        {
            row["leaseId"] = json!("worker:<uuid>");
        }
    }
    jobs
}

#[test]
fn compare_notice_destinations_and_jobs_with_node() {
    let cases = Cases::from_node();
    assert_eq!(cases.1.len(), 11);
    for test in &cases.1 {
        let name = test["name"].as_str().unwrap();
        let mut repo = cases.open(name);
        let observed = repo
            .transaction(|tx| queue::next(tx, start(), |_| true))
            .unwrap();
        assert_eq!(
            observed,
            (!test["id"].is_null()).then_some(Kind::Mail),
            "{name}"
        );
        let mut messages = vec![];
        let id = mail::run_next_with_notices(&mut repo, "worker", ORIGIN, start, sign, |message| {
            messages.push(message);
            Outcome::Accepted
        })
        .unwrap();
        assert_eq!(json!(id), test["id"], "{name}");
        assert_eq!(json!(messages), test["messages"], "{name}");
        assert_eq!(
            canonical(json!([repo.job()])),
            canonical(test["jobs"].clone()),
            "{name}"
        );
        assert_eq!(
            mail::run_next_with_notices(&mut repo, "worker", ORIGIN, start, sign, |_| panic!()),
            Ok(None)
        );
    }
}

#[test]
fn delayed_and_uncertain_replies_never_retarget_the_same_idempotency_key() {
    let cases = Cases::from_node();
    let mut repo = cases.open("active");
    let before = repo.job();
    assert_eq!(
        mail::run_next(&mut repo, "worker", ORIGIN, start, sign, |_| panic!()),
        Ok(None)
    );
    assert_eq!(repo.job(), before);
    let mut sent = None;
    mail::run_next_with_notices(&mut repo, "worker", ORIGIN, start, sign, |message| {
        sent = Some(message);
        Outcome::Unknown
    })
    .unwrap();
    let unknown = repo.job();
    assert_eq!(unknown["lastError"], "mail_delivery_unknown");
    assert_eq!(unknown["noticeFingerprint"].as_str().unwrap().len(), 64);
    assert!(!unknown.to_string().contains("example.test"));
    repo.support("new@example.test");
    let retry = || start() + Duration::seconds(2);
    assert_eq!(
        mail::run_next_with_notices(&mut repo, "worker", ORIGIN, retry, sign, |_| panic!()),
        Err(Error::StaleRevision)
    );
    assert_eq!(
        repo.job()["noticeFingerprint"],
        unknown["noticeFingerprint"]
    );
    assert_eq!(repo.job()["lastError"], "mail_delivery_unknown");
    repo.support("current@example.test");
    let now = || start() + Duration::seconds(6);
    mail::run_next_with_notices(&mut repo, "worker", ORIGIN, now, sign, |message| {
        assert_eq!(Some(message), sent);
        Outcome::Accepted
    })
    .unwrap();
    assert_eq!(repo.job()["state"], "done");
    assert!(repo.job().get("noticeFingerprint").is_none());
}

#[test]
fn stale_sender_and_invalid_contact_cannot_finish_or_redirect() {
    let cases = Cases::from_node();
    let mut repo = cases.open("active");
    let clock = Cell::new(start());
    assert_eq!(
        mail::run_next_with_notices(
            &mut repo,
            "worker",
            ORIGIN,
            || clock.get(),
            sign,
            |_| {
                clock.set(start() + Duration::minutes(5));
                Outcome::Accepted
            }
        ),
        Err(Error::StaleRevision)
    );
    let expired = repo.job();
    assert_eq!(expired["state"], "running");
    assert!(expired.get("noticeFingerprint").is_some());
    repo.support("invalid\r\n@example.test");
    assert_eq!(
        mail::run_next_with_notices(
            &mut repo,
            "worker",
            ORIGIN,
            || clock.get(),
            sign,
            |_| panic!()
        ),
        Err(Error::InvalidEmail)
    );
    assert_eq!(repo.job()["state"], "failed");
    assert_eq!(
        repo.job()["noticeFingerprint"],
        expired["noticeFingerprint"]
    );
}

#[test]
fn mixed_queue_returns_one_eligible_kind_at_a_time_without_claiming() {
    let cases = Cases::from_node();
    let mut repo = cases.open("future");
    let pending = repo.job();
    let kinds = [
        ("event", Kind::Event),
        ("reconcile", Kind::Reconcile),
        ("capture", Kind::Capture),
        ("create_order", Kind::CreateOrder),
        ("package", Kind::Package),
        ("discord", Kind::Discord),
        ("login_email", Kind::Mail),
        ("claim_email", Kind::Mail),
        ("verify_email", Kind::Mail),
        ("gift_email", Kind::Mail),
        ("creator_notice", Kind::Mail),
    ];
    repo.transaction(|tx| {
        let mut job = pending.clone();
        job["dueAt"] = json!("2025-01-01T00:00:00.000Z");
        job["kind"] = json!("unrecognized");
        job["id"] = json!("a");
        tx.insert("job", &job, None)?;
        for (i, (name, _)) in kinds.iter().enumerate().rev() {
            job["dueAt"] = json!(format!("2026-01-{:02}T00:00:00.000Z", i + 1));
            job["id"] = json!(format!("job-{i}"));
            job["kind"] = json!(name);
            tx.insert("job", &job, None)?;
        }
        let all = tx.list("job")?;
        assert_eq!(
            queue::next(tx, start(), |k| k == Kind::Discord)?,
            Some(Kind::Discord)
        );
        assert_eq!(queue::next(tx, start(), |_| false)?, None);
        assert_eq!(all, tx.list("job")?);
        for (i, (_, kind)) in kinds.iter().enumerate() {
            assert_eq!(queue::next(tx, start(), |_| true)?, Some(*kind));
            let mut job = tx.get("job", &format!("job-{i}"))?.unwrap();
            job["state"] = json!("done");
            tx.update("job", &job)?;
        }
        assert_eq!(queue::next(tx, start(), |_| true)?, None);
        Ok(())
    })
    .unwrap();
    assert_eq!(repo.job(), pending);
}
