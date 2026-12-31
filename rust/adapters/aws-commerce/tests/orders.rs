#![cfg(feature = "management")]
mod common;
use serde_json::{Value, json};
use std::cell::Cell;
use time::{Duration, OffsetDateTime};
use tokio::runtime::Handle;
use ubeeq_aws_commerce::{Store, orders::CaptureProvider};
use ubeeq_commerce::{Error, Result, Transaction, capture::Observation};
const START: i128 = 1706704496789000000;

async fn edit(store: &Store, kind: &str, id: &str, field: &str, value: Value) -> Result<()> {
    store
        .transaction(|tx| {
            let mut row = tx.get(kind, id)?.unwrap();
            row[field] = value;
            tx.update(kind, &row)
        })
        .await
}

fn app(row: &Value, order: &Value) {
    assert_eq!(row["deploymentId"], order["deploymentId"]);
    assert_eq!(row["id"], order["connectionId"]);
    assert_eq!(row["ownerId"], "writer");
    assert_eq!(row["environment"], "sandbox");
    assert_eq!(row["credentialReference"], "test/reference");
}
async fn create(store: &Store, case: &Value) {
    let mode = case["mode"].as_str().unwrap();
    let now = Cell::new(OffsetDateTime::from_unix_timestamp_nanos(START).unwrap());
    let sends = Cell::new(0);
    let run = || {
        store.create_checkout_order(
            "fixture",
            || now.get(),
            async |order, offer| {
                assert_eq!(order["offerVersionId"], offer["id"]);
                if mode == "create-denied" {
                    return Err(Error::ForeignScope);
                }
                if mode == "create-edited" {
                    edit(store, "offer", "book", "title", json!("edited")).await?;
                }
                Ok(())
            },
            async |order, _, connection| {
                app(connection, order);
                assert_eq!(order["reference"], "ref-charge");
                assert_eq!(order["state"], "creating");
                assert!(order["providerOrderId"].is_null());
                sends.set(sends.get() + 1);
                match mode {
                    "create-lost" if sends.get() == 1 => return Err(Error::WorkUnavailable),
                    "create-erased-during" => {
                        edit(
                            store,
                            "customer",
                            "buyer",
                            "erasedAt",
                            json!("2024-01-31T12:34:56.789Z"),
                        )
                        .await?
                    }
                    "create-late" => now.set(now.get() + Duration::minutes(5)),
                    _ => {}
                }
                Ok(case["receipt"].clone())
            },
        )
    };
    let first = run().await;
    let calls = match mode {
        "create-erased" | "create-denied" | "create-foreign" => {
            assert_eq!(first, Err(Error::ForeignScope));
            0
        }
        "create-erased-during" | "create-merchant" => {
            assert_eq!(first, Err(Error::ForeignScope));
            1
        }
        "create-edited" => {
            assert_eq!(first, Err(Error::StaleRevision));
            0
        }
        "create-late" => {
            assert_eq!(first, Err(Error::StaleRevision));
            1
        }
        "create-invalid" => {
            assert_eq!(first, Err(Error::InvalidRecord));
            1
        }
        "create-expired" => {
            assert_eq!(first, Ok(None));
            0
        }
        "create-lost" => {
            assert_eq!(first, Err(Error::WorkUnavailable));
            assert_eq!(run().await, Ok(None));
            now.set(now.get() + Duration::seconds(3));
            assert!(run().await.unwrap().is_some());
            2
        }
        _ => {
            assert!(first.unwrap().is_some());
            1
        }
    };
    if mode != "create-late" {
        assert_eq!(run().await, Ok(None));
    }
    assert_eq!(sends.get(), calls);
}

struct Provider<'a> {
    mode: &'a str,
    store: &'a Store,
    now: &'a Cell<OffsetDateTime>,
    evidence: &'a Value,
    reads: u32,
    writes: u32,
    eligibility: u32,
}

impl CaptureProvider for Provider<'_> {
    type Approval<'a> = &'a str;
    fn eligible(&mut self, order: &Value, offer: &Value) -> Result<()> {
        assert_eq!(order["offerVersionId"], offer["id"]);
        self.eligibility += 1;
        if self.mode == "capture-denied" && self.eligibility == 2 {
            return Err(Error::ForeignScope);
        }
        Ok(())
    }

    async fn observe<'a>(
        &mut self,
        order: &'a Value,
        connection: &Value,
    ) -> Result<Observation<&'a str>> {
        app(connection, order);
        self.reads += 1;
        if self.mode == "capture-before-send" {
            edit(
                self.store,
                "customer",
                "buyer",
                "erasedAt",
                json!("2024-01-31T12:34:56.789Z"),
            )
            .await?;
        }
        if self.mode == "capture-stale" {
            edit(self.store, "offer", "book", "title", json!("changed")).await?;
        }
        Ok(match self.mode {
            "capture-wait" => Observation::AwaitingApproval,
            "capture-unknown" => return Err(Error::WorkUnavailable),
            "capture-existing" => Observation::Evidence(vec![self.evidence.clone()]),
            "capture-lost" | "capture-late" if self.reads > 1 => {
                Observation::Evidence(vec![self.evidence.clone()])
            }
            _ => Observation::Approved(order["providerOrderId"].as_str().unwrap()),
        })
    }
    async fn capture(&mut self, approval: Self::Approval<'_>, order: &Value) -> Result<Vec<Value>> {
        assert_eq!(approval, "ORDER");
        assert_eq!(order["captureRequestId"], "stable-charge");
        self.writes += 1;
        assert_eq!(self.writes, 1, "second capture");
        let count = self
            .store
            .transaction(|tx| {
                Ok(tx
                    .list("audit")?
                    .into_iter()
                    .filter(|v| v["action"] == "capture.request")
                    .count())
            })
            .await?;
        assert_eq!(count, 1, "intent was not durable before sending");
        match self.mode {
            "capture-lost" | "capture-uncertain" => return Err(Error::WorkUnavailable),
            "capture-late" => self.now.set(self.now.get() + Duration::minutes(5)),
            "capture-empty" => return Ok(vec![]),
            _ => {}
        }
        Ok(vec![self.evidence.clone()])
    }
}

fn capture(store: &Store, case: &Value) {
    let mode = case["mode"].as_str().unwrap();
    let now = Cell::new(OffsetDateTime::from_unix_timestamp_nanos(START).unwrap());
    let mut provider = Provider {
        mode,
        store,
        now: &now,
        evidence: &case["evidence"],
        reads: 0,
        writes: 0,
        eligibility: 0,
    };
    let run = |provider: &mut Provider<'_>| {
        store.capture_checkout(Handle::current(), "fixture", || now.get(), provider)
    };
    let first = run(&mut provider);
    let expected = match mode {
        "capture-erased" | "capture-foreign" => {
            assert_eq!(first, Err(Error::ForeignScope));
            (0, 0)
        }
        "capture-denied" | "capture-before-send" => {
            assert_eq!(first, Err(Error::ForeignScope));
            (1, 0)
        }
        "capture-stale" => {
            assert_eq!(first, Err(Error::StaleRevision));
            (1, 0)
        }
        "capture-wait" | "capture-unknown" | "capture-existing" => {
            assert!(first.unwrap().is_some());
            (1, 0)
        }
        "capture-uncertain" | "capture-lost" | "capture-late" | "capture-empty" => {
            if mode == "capture-late" {
                assert_eq!(first, Err(Error::StaleRevision));
                assert_eq!(now.get().unix_timestamp_nanos(), START + 300_000_000_000);
            } else {
                assert!(first.unwrap().is_some());
                assert_eq!(run(&mut provider), Ok(None));
                provider.now.set(provider.now.get() + Duration::seconds(3));
            }
            assert!(run(&mut provider).unwrap().is_some());
            (2, 1)
        }
        _ => {
            assert!(first.unwrap().is_some());
            (1, 1)
        }
    };
    assert_eq!(run(&mut provider), Ok(None));
    assert_eq!((provider.reads, provider.writes), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run adapters/aws/scripts/verify-commerce-order-workers.mjs with DynamoDB Local"]
async fn orders() {
    for (store, case) in common::fixtures("orders") {
        let mode = case["mode"].as_str().unwrap();
        eprintln!("checking {mode}");
        if mode.starts_with("create-") {
            create(&store, &case).await
        } else {
            tokio::task::spawn_blocking(move || capture(&store, &case))
                .await
                .unwrap();
        }
    }
}
