#![cfg(feature = "management")]
use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
use serde_json::{Value, json};
use std::{cell::Cell, env, time::Duration};
use time::OffsetDateTime;
use ubeeq_aws_commerce::{Store, observations::Checks};
use ubeeq_commerce::{Error, Result, Transaction};

const SCHEDULE: Checks = Checks::Schedule {
    limit: 100,
    recent_days: 30,
};

fn connection(app: &Value, deployment: &str) {
    assert_eq!(app["id"], "app");
    assert_eq!(app["merchantId"], "seller");
    assert_eq!(app["deploymentId"], deployment);
    assert_eq!(app["ownerId"], "writer");
    assert_eq!(app["environment"], "sandbox");
}

async fn exercise(store: &Store, case: &Value) -> Result<()> {
    let deployment = case["deployment"].as_str().unwrap();
    let mode = case["mode"].as_str().unwrap();
    let start = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let clock = Cell::new(start);
    let key = hmac::Key::new(hmac::HMAC_SHA256, &[b'x'; 32]);
    let sign = |data: &[u8]| URL_SAFE_NO_PAD.encode(hmac::sign(&key, data).as_ref());
    let secs = Duration::from_secs(1);
    for (name, timeout) in [
        ("", secs),
        ("x\n", secs),
        ("w", Duration::ZERO),
        ("w", Duration::from_secs(300)),
    ] {
        assert!(matches!(
            store.observations(name, timeout, || clock.get(), sign),
            Err(Error::InvalidRecord)
        ));
    }
    let timeout = if mode == "timeout" {
        Duration::from_millis(5)
    } else {
        secs
    };
    let worker = store.observations("fixture", timeout, || clock.get(), sign)?;
    let reads = Cell::new(0);
    let evidence = &case["evidence"];
    if let Some(event_type) = case["event"].as_str() {
        let attempt = worker
            .event(async |app, kind, resource| {
                connection(app, deployment);
                assert_eq!(kind, event_type);
                assert_eq!(resource, &json!({"id":"CAP"}));
                reads.set(reads.get() + 1);
                match mode {
                    "timeout" => std::future::pending().await,
                    "malformed" => return Ok(vec![json!({"captureId":"CAP"})]),
                    "mismatch" => {
                        return Ok(vec![evidence.clone(), {
                            let mut other = evidence.clone();
                            other["captureId"] = json!("OTHER");
                            other
                        }]);
                    }
                    "late" => clock.set(start + time::Duration::minutes(5)),
                    "lost-lease" => {
                        store
                            .transaction(|tx| {
                                let mut job = tx
                                    .list("job")?
                                    .into_iter()
                                    .find(|j| j["kind"] == "event")
                                    .unwrap();
                                job["leaseId"] = json!("replacement");
                                tx.update("job", &job)
                            })
                            .await?;
                    }
                    _ => {}
                }
                Ok(vec![evidence.clone()])
            })
            .await;
        match mode {
            "late" | "lost-lease" => assert_eq!(attempt, Err(Error::StaleRevision)),
            "timeout" => assert_eq!(attempt, Err(Error::WorkUnavailable)),
            "malformed" | "expired" => assert_eq!(attempt, Err(Error::InvalidRecord)),
            "disconnected" | "foreign" | "missing" | "mismatch" => {
                assert_eq!(attempt, Err(Error::ForeignScope))
            }
            _ => assert!(attempt?.is_some()),
        }
        let skipped = matches!(
            mode,
            "expired"
                | "disconnected"
                | "foreign"
                | "missing"
                | "approve-event"
                | "revoke-event"
                | "unrelated"
        );
        assert_eq!(reads.get(), usize::from(!skipped));
        if mode == "late" {
            // Only a new owner may recover the expired lease.
            let replacement = store.observations("replacement", secs, || clock.get(), sign)?;
            assert!(
                replacement
                    .event(async |app, _, _| {
                        connection(app, deployment);
                        Ok(vec![evidence.clone()])
                    })
                    .await?
                    .is_some()
            );
        }
        assert_eq!(
            worker
                .event(async |_, _, _| panic!("replayed event"))
                .await?,
            None
        );
    } else {
        assert_eq!(
            worker
                .reconcile(Checks::AlreadyScheduled, async |_, _| panic!(
                    "unexpected admission"
                ))
                .await?,
            None
        );
        let attempt = worker
            .reconcile(SCHEDULE, async |app, check| {
                connection(app, deployment);
                let payment = matches!(mode, "reverse" | "rotation");
                assert_eq!(check.is_payment(), payment);
                assert_eq!(
                    check.source()["providerOrderId"],
                    if mode == "subscription" {
                        "I-1"
                    } else {
                        "O-CAP"
                    }
                );
                reads.set(reads.get() + 1);
                if mode == "rotation" {
                    store
                        .transaction(|tx| tx.record_verified_payment(check.source()))
                        .await?;
                }
                if payment {
                    let mut row = evidence.clone();
                    row["status"] = json!("reversed");
                    return Ok((vec![row], None));
                }
                if mode == "edited" {
                    store
                        .transaction(|tx| {
                            let mut current = check.source().clone();
                            current["state"] = json!("failed");
                            tx.update("checkout", &current)
                        })
                        .await?;
                }
                Ok((vec![], case["status"].as_str().map(str::to_owned)))
            })
            .await;
        match mode {
            "rotation" | "edited" => assert_eq!(attempt, Err(Error::StaleRevision)),
            "unconfirmed" => assert_eq!(attempt, Err(Error::WorkUnavailable)),
            "wrong-merchant" => assert_eq!(attempt, Err(Error::ForeignScope)),
            _ => assert!(attempt?.is_some()),
        }
        assert_eq!(reads.get(), usize::from(mode != "wrong-merchant"));
        assert_eq!(
            worker
                .reconcile(SCHEDULE, async |_, _| panic!("rescheduled twice"))
                .await?,
            None
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "run adapters/aws/scripts/verify-commerce-observations.mjs with DynamoDB Local"]
async fn observation_contract() {
    let port = env::var("OBS_PORT").unwrap().parse::<u16>().unwrap();
    let table = env::var("OBS_TABLE").unwrap();
    assert!(table.starts_with("rust-commerce-observe-"));
    let client = Client::from_conf(
        aws_sdk_dynamodb::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .credentials_provider(Credentials::new(
                "DUMMYLOCALTEST",
                "DUMMYLOCALTEST",
                None,
                None,
                "fixture",
            ))
            .region(Region::new("us-east-1"))
            .endpoint_url(format!("http://127.0.0.1:{port}"))
            .build(),
    );
    let cases: Vec<Value> = serde_json::from_str(&env::var("OBS_CASES").unwrap()).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        let store = Store::new(
            client.clone(),
            &table,
            case["deployment"].as_str().unwrap(),
            &"x".repeat(32),
            "PK",
            "SK",
        )
        .unwrap();
        eprintln!("observing {}", case["mode"]);
        exercise(&store, case).await.unwrap();
    }
}
