//! Run under an actual shared-storage lease. The test vault only records calls.
#![cfg(feature = "management")]
mod common;
#[path = "retirement/scheduler.rs"]
mod scheduler;
use serde_json::Value;
use time::OffsetDateTime;
use ubeeq_aws_commerce::Store;
use ubeeq_commerce::{
    management::{
        Manager,
        connections::{Command, Completion},
    },
    mapping::Actor,
    member::Repository,
};

fn run(store: Store, case: Value) {
    let deployment = case["deployment"].as_str().unwrap();
    let mode = case["mode"].as_str().unwrap();
    let now = OffsetDateTime::from_unix_timestamp_nanos(1_706_704_496_789_000_000).unwrap();
    let manager = Manager::authorize(
        Actor {
            deployment,
            owner: "writer",
            subject: "migration-worker",
        },
        |_| true,
    )
    .unwrap();
    let (mut repo, locks) = store.storage_repository(tokio::runtime::Handle::current());
    let guard = locks.acquire_connection("writer", "sandbox").unwrap();
    let mut actions = vec![];
    for pass in 0..2 {
        let mut prior = repo
            .transaction(|tx| {
                tx.change_paypal(&manager, "sandbox", Command::Maintain { id: "app" }, now)
            })
            .unwrap()
            .unwrap();
        for reference in prior.retired().unwrap() {
            let allowed = repo
                .transaction(|tx| {
                    tx.can_retire_paypal_credential(&manager, "sandbox", &prior, &reference)
                })
                .unwrap();
            if !allowed {
                continue;
            }
            guard.verify_current().unwrap();
            let key = reference
                .strip_prefix(deployment)
                .unwrap()
                .strip_prefix('/')
                .unwrap();
            actions.push(key.to_owned());
            if mode == "lost-reply" && pass == 0 && key == "old" {
                continue;
            }
            prior = repo
                .transaction(|tx| {
                    tx.change_paypal(
                        &manager,
                        "sandbox",
                        Command::Complete {
                            prior: &prior,
                            outcome: Completion::Retired(&reference),
                        },
                        now,
                    )
                })
                .unwrap()
                .unwrap();
        }
    }
    assert_eq!(serde_json::json!(actions), case["expectedCalls"], "{mode}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run adapters/aws/scripts/verify-commerce-retirement.mjs with DynamoDB Local"]
async fn retirement() {
    for (store, case) in common::fixtures("retirement") {
        if case["scheduler"] == true {
            scheduler::check(store, case).await;
            continue;
        }
        tokio::task::spawn_blocking(move || run(store, case))
            .await
            .unwrap();
    }
}
