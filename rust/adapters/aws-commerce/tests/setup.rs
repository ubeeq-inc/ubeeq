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
use ubeeq_commerce::{
    Error, Result, Transaction,
    member::{
        Config,
        session::{
            discord::{Guild, Session, Source},
            recovery::Actor,
        },
    },
};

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
        if matches!(self.mode, "wrong-vault" | "direct-wrong-vault") {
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
            "change-before" | "direct-change-before" => self.change(false).await.unwrap(),
            "share-before" => self.change(true).await.unwrap(),
            "absent" => return Ok(Lookup::Absent),
            "read-error" => return Err(Error::Storage),
            "lost-reply" | "direct-lost-reply" if *self.revoked.lock().unwrap() => {
                return Ok(Lookup::Absent);
            }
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
            "lost-reply" | "direct-lost-reply" => {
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

async fn finish(vault: &Local<'_>) {
    let store = vault.store;
    let session = Session {
        actor: &Actor::Standard {
            user: "actor",
            subject: "actor",
        },
        config: &Config::default(),
    };
    let pending = store
        .transaction(|tx| session.setup(tx, "author", "a", now()))
        .await
        .unwrap();
    let clean = || store.cleanup_consumed_discord_setup(vault, &pending, now);
    if vault.mode == "direct-pending" {
        // Even after expiry this path needs a committed configuration.
        assert_eq!(clean().await, Err(Error::StaleRevision));
        assert_eq!(
            store
                .cleanup_consumed_discord_setup(vault, &pending, || now() + Duration::days(1))
                .await,
            Err(Error::StaleRevision)
        );
        return;
    }
    let guild = Guild::parse(
        &json!({"guildId":"15","roleIds":["16"],"inviteUrl":"https://discord.gg/abc"}),
    )
    .unwrap();
    assert!(
        store
            .transaction(|tx| session.configure(
                tx,
                Source::Setup(&pending),
                &guild,
                &[json!({"id":"16","name":"Role"})],
                now()
            ))
            .await
            .unwrap()
    );
    match vault.mode {
        "direct-shared" | "direct-pending-payment" => {
            assert_eq!(clean().await, Err(Error::IdentityConflict))
        }
        "direct-wrong-vault" => assert_eq!(clean().await, Err(Error::ForeignScope)),
        "direct-replaced" => {
            vault.change(false).await.unwrap();
            assert_eq!(clean().await, Err(Error::StaleRevision));
        }
        "direct-change-before" => assert_eq!(clean().await, Err(Error::StaleRevision)),
        "direct-lost-reply" => {
            assert_eq!(clean().await, Err(Error::Storage));
            assert!(
                store
                    .transaction(|tx| tx.get("discordSetup", "a"))
                    .await
                    .unwrap()
                    .is_some()
            );
            clean().await.unwrap();
        }
        "direct" => {
            clean().await.unwrap();
            clean().await.unwrap();
        }
        _ => panic!("unexpected direct fixture"),
    }
    // No cleanup outcome may roll back the configuration or add an audit.
    store
        .transaction(|tx| {
            let guilds = tx.list("guild")?;
            assert_eq!(guilds.len(), 1);
            assert_eq!(guilds[0]["roleLabels"]["16"], "Role");
            let audits = tx.list("audit")?;
            assert_eq!(audits.len(), 1);
            assert_eq!(audits[0]["actorId"], "actor");
            Ok(())
        })
        .await
        .unwrap();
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
        if mode.starts_with("direct") {
            finish(&vault).await;
            assert_eq!(json!(*vault.calls.lock().unwrap()), case["calls"], "{mode}");
            continue;
        }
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
