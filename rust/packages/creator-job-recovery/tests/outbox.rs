//! Protocol contracts with fixture persistence; the downstream SDK comparison
//! separately qualifies real durable records and financial writes.
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
use ubeeq_creator_job_recovery::{
    Artifacts, Error, Namespace, Options, ProcessingPolicy, Quota, Recovery, Result, Row, Store,
    Transaction,
};
type Key = (Namespace, String, String);
#[derive(Default)]
struct Records(RefCell<BTreeMap<Key, Row>>, RefCell<bool>);
struct Tx<'a> {
    store: &'a Records,
    writes: Vec<(Key, Row)>,
}
impl Store for Records {
    type Tx<'a> = Tx<'a>;
    async fn begin(&self) -> Result<Tx<'_>> {
        Ok(Tx {
            store: self,
            writes: vec![],
        })
    }
    async fn list(&self, namespace: Namespace) -> Result<Vec<Row>> {
        Ok(self
            .0
            .borrow()
            .iter()
            .filter(|(k, _)| k.0 == namespace)
            .map(|(_, v)| v.clone())
            .collect())
    }
    async fn read(&self, namespace: Namespace, creator: &str, id: &str) -> Result<Option<Row>> {
        Ok(self
            .0
            .borrow()
            .get(&(namespace, creator.into(), id.into()))
            .cloned())
    }
}
impl Transaction for Tx<'_> {
    async fn read(&mut self, namespace: Namespace, creator: &str, id: &str) -> Result<Option<Row>> {
        self.store.read(namespace, creator, id).await
    }
    async fn write(
        &mut self,
        namespace: Namespace,
        creator: &str,
        id: &str,
        value: Value,
        previous: u64,
    ) -> Result<()> {
        self.writes.push((
            (namespace, creator.into(), id.into()),
            Row {
                value,
                revision: previous + 1,
            },
        ));
        Ok(())
    }
    async fn audit(&mut self, creator: &str, actor: &str, action: &str, id: &str) -> Result<()> {
        self.write(
            Namespace::Audit,
            creator,
            action,
            json!({"actor":actor,"action":action,"id":id}),
            0,
        )
        .await
    }
    async fn commit(self) -> Result<()> {
        let lost_ack = *self.store.1.borrow()
            && self
                .writes
                .iter()
                .any(|(k, row)| k.0 == Namespace::Settlements && row.value["state"] == "settled");
        self.store.0.borrow_mut().extend(self.writes);
        if lost_ack {
            *self.store.1.borrow_mut() = false;
            return Err(Error::external("accepted acknowledgement reply lost"));
        }
        Ok(())
    }
}
struct Usage {
    fail: bool,
    delivered: RefCell<Vec<Value>>,
}
impl Quota for &Usage {
    async fn reserve(&self, _: Value) -> Result<Value> {
        Ok(json!({"allowed":true}))
    }
    async fn settle(&self, input: Value) -> Result<()> {
        if self.fail {
            return Err(Error::external("reply unavailable"));
        }
        self.delivered.borrow_mut().push(input);
        Ok(())
    }
}
struct NoOutput;
impl Artifacts for NoOutput {
    async fn recover(&self, _: &Value) -> Result<Option<Value>> {
        Ok(None)
    }
}
struct Policy(bool);
impl ProcessingPolicy for Policy {
    fn consume(&self, _: &Value, _: bool) -> Result<bool> {
        if self.0 {
            Err(Error {
                code: Some("RECONCILIATION_REQUIRED".into()),
                status: Some(503),
                message: "original input unavailable".into(),
            })
        } else {
            Ok(false)
        }
    }
}
fn records() -> Records {
    Records(
        RefCell::new(BTreeMap::from([(
            (Namespace::Jobs, "creator".into(), "job".into()),
            Row {
                revision: 4,
                value: json!({"id":"job","creatorId":"creator","actorId":"actor","state":"failed","reservationAttempted":true,"reservation":{"operation":"render","processingCreditsDelta":2},"unknown":{"retain":[1,2,3]}}),
            },
        )])),
        RefCell::new(false),
    )
}
struct WakeThread(std::thread::Thread);
impl Wake for WakeThread {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn run<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(WakeThread(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}
#[test]
fn unknown_processing_policy_cannot_create_financial_closure() {
    run(async {
        let records = records();
        let usage = Usage {
            fail: false,
            delivered: RefCell::new(vec![]),
        };
        let error = Recovery::new(&records, &usage, NoOutput, Policy(true))
            .drain(Options::default())
            .await
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("RECONCILIATION_REQUIRED"));
        assert!(
            records
                .list(Namespace::Settlements)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(usage.delivered.borrow().is_empty());
        let job = records
            .read(Namespace::Jobs, "creator", "job")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.revision, 4);
        assert_eq!(job.value.get("reservationClosed"), None);
    });
}
#[test]
fn deferred_policy_error_is_durable_and_repair_clears_it_only_after_delivery() {
    run(async {
        let records = records();
        let usage = Usage {
            fail: false,
            delivered: RefCell::new(vec![]),
        };
        for _ in 0..2 {
            Recovery::new(&records, &usage, NoOutput, Policy(true))
                .drain(Options {
                    best_effort: true,
                    ..Options::default()
                })
                .await
                .unwrap();
        }
        assert_eq!(records.list(Namespace::Audit).await.unwrap().len(), 1);
        assert_eq!(
            records
                .read(Namespace::Jobs, "creator", "job")
                .await
                .unwrap()
                .unwrap()
                .value["recoveryErrorCode"],
            "RECONCILIATION_REQUIRED"
        );
        Recovery::new(&records, &usage, NoOutput, Policy(false))
            .drain(Options::default())
            .await
            .unwrap();
        let job = records
            .read(Namespace::Jobs, "creator", "job")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.value["unknown"], json!({"retain":[1,2,3]}));
        assert_eq!(job.value["reservationClosed"], true);
        assert_eq!(job.value.get("recoveryErrorCode"), None);
        assert_eq!(records.list(Namespace::Audit).await.unwrap().len(), 2);
        assert_eq!(usage.delivered.borrow().len(), 1);
    });
}
#[test]
fn unknown_settlement_response_preserves_pending_outbox_for_replay() {
    run(async {
        let records = records();
        let usage = Usage {
            fail: true,
            delivered: RefCell::new(vec![]),
        };
        Recovery::new(&records, &usage, NoOutput, Policy(false))
            .drain(Options {
                best_effort: true,
                ..Options::default()
            })
            .await
            .unwrap();
        let pending = records
            .list(Namespace::Settlements)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(pending.value["state"], "pending");
        let repaired = Usage {
            fail: false,
            delivered: RefCell::new(vec![]),
        };
        Recovery::new(&records, &repaired, NoOutput, Policy(false))
            .drain(Options::default())
            .await
            .unwrap();
        assert_eq!(repaired.delivered.borrow()[0], pending.value["input"]);
        assert_eq!(
            records.list(Namespace::Settlements).await.unwrap()[0].value["state"],
            "settled"
        );
    });
}

#[test]
fn accepted_ack_with_lost_response_cannot_mint_an_unrecoverable_error_marker() {
    run(async {
        let records = records();
        *records.1.borrow_mut() = true;
        let usage = Usage {
            fail: false,
            delivered: RefCell::new(vec![]),
        };
        let recovery = Recovery::new(&records, &usage, NoOutput, Policy(false));
        recovery
            .drain(Options {
                best_effort: true,
                ..Options::default()
            })
            .await
            .unwrap();
        recovery.drain(Options::default()).await.unwrap();
        assert_eq!(
            records.list(Namespace::Settlements).await.unwrap()[0].value["state"],
            "settled"
        );
        assert_eq!(
            records
                .read(Namespace::Jobs, "creator", "job")
                .await
                .unwrap()
                .unwrap()
                .value
                .get("recoveryErrorCode"),
            None
        );
        assert!(records.list(Namespace::Audit).await.unwrap().is_empty());
        assert_eq!(usage.delivered.borrow().len(), 1);
    });
}
