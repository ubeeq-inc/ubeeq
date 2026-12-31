//! Exercise secret-free host callbacks against the encrypted local repository.
#![cfg(feature = "management")]
mod common;

use serde_json::{Value, json};
use std::sync::Mutex;
use time::{Duration, OffsetDateTime};
use ubeeq_aws_commerce::{
    Store,
    setup::{Lookup, Report, Vault},
};
use ubeeq_commerce::{Error, Result, Transaction};

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(1_706_704_496_789_000_000).unwrap()
}

struct Local<'a> {
    store: &'a Store,
    mode: &'a str,
    deployment: &'a str,
    calls: Mutex<Vec<&'static str>>,
    revoked: Mutex<bool>,
}

impl Local<'_> {
    async fn change(&self, alias: bool) -> Result<()> {
        self.store
            .transaction(|tx| {
                let mut row = tx.get("discordSetup", "a")?.unwrap();
                if alias {
                    row["id"] = "b".into();
                    row["ownerId"] = "other".into();
                    row["expiresAt"] = "2024-02-01T00:00:00.000Z".into();
                    tx.insert("discordSetup", &row, None)
                } else {
                    // A stale delete must also stop on a change that reuses
                    // the same reference and leaves the row expired.
                    row["subjectId"] = "replacement".into();
                    if self.mode == "change-after" {
                        row["credentialReference"] = format!("{}/b", self.deployment).into();
                        row["expiresAt"] = "2024-02-01T00:00:00.000Z".into();
                    }
                    tx.update("discordSetup", &row)
                }
            })
            .await
    }
}

impl Vault for Local<'_> {
    type Ticket = String;
    fn deployment(&self) -> &str {
        if self.mode == "wrong-vault" {
            "other"
        } else {
            self.deployment
        }
    }
    async fn lookup(&self, owner: &str, reference: &str) -> Result<Lookup<Self::Ticket>> {
        assert_eq!(owner, "author");
        self.calls.lock().unwrap().push("lookup");
        let Some(key) = reference.strip_prefix(&format!("{}/", self.deployment)) else {
            return Ok(Lookup::Conflict);
        };
        assert!(matches!(key, "a" | "b"));
        match self.mode {
            "change-before" => self.change(false).await.unwrap(),
            "share-before" => self.change(true).await.unwrap(),
            "absent" => return Ok(Lookup::Absent),
            "read-error" => return Err(Error::Storage),
            "lost-reply" if *self.revoked.lock().unwrap() => return Ok(Lookup::Absent),
            _ => (),
        }
        Ok(Lookup::Found(key.to_owned()))
    }
    async fn revoke(&self, ticket: Self::Ticket) -> Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(if ticket == "a" { "first" } else { "second" });
        match self.mode {
            "change-after" => self.change(false).await.unwrap(),
            "share-after" => self.change(true).await.unwrap(),
            "failed" => return Err(Error::Storage),
            "rotate" if ticket == "a" => return Err(Error::Storage),
            "lost-reply" => {
                let mut revoked = self.revoked.lock().unwrap();
                assert!(!*revoked);
                *revoked = true;
                return Err(Error::Storage);
            }
            _ => (),
        }
        Ok(())
    }
}

fn assert_counts(report: Report, expected: &Value) {
    assert_eq!(
        json!([
            report.removed,
            report.conflicts,
            report.retryable,
            report.remaining
        ]),
        *expected
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run adapters/aws/scripts/verify-commerce-setup-cleanup.mjs with DynamoDB Local"]
async fn cleanup() {
    for (store, case) in common::fixtures("setup") {
        let mode = case["mode"].as_str().unwrap();
        let vault = Local {
            store: &store,
            mode,
            deployment: case["deployment"].as_str().unwrap(),
            calls: Mutex::default(),
            revoked: Mutex::default(),
        };
        let limit = if mode == "rotate" { 1 } else { 10 };
        assert_eq!(
            store.cleanup_discord_setups(&vault, 0, now).await,
            if mode == "wrong-vault" {
                Err(Error::ForeignScope)
            } else {
                Err(Error::InvalidRecord)
            }
        );
        let first = store.cleanup_discord_setups(&vault, limit, now).await;
        if mode == "wrong-vault" {
            assert_eq!(first, Err(Error::ForeignScope));
        } else {
            assert_counts(first.unwrap(), &case["report"]);
        }
        if matches!(mode, "expired" | "lost-reply" | "rotate") {
            let second = store
                .cleanup_discord_setups(&vault, limit, || now() + Duration::minutes(1))
                .await;
            assert_counts(second.unwrap(), &case["second"]);
        }
        assert_eq!(json!(*vault.calls.lock().unwrap()), case["calls"], "{mode}");
    }
}
