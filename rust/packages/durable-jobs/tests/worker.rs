use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    task::{Context, Poll, Waker},
};
use ubeeq_durable_jobs::{
    Condition, Error, Notifications, ObservedLease, Page, Queue, Result, Store,
    worker::{Consumers, Dispatcher, Host, Repair, Website},
};

fn run<T>(future: impl Future<Output = T>) -> T {
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("fixture must not perform I/O"),
    }
}

#[derive(Default)]
struct Records {
    jobs: RefCell<Vec<Value>>,
    lost_ack: Cell<bool>,
}
impl Store for Records {
    async fn read(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.jobs.borrow().iter().find(|v| v["id"] == id).cloned())
    }
    async fn page(&self, _: Option<Value>) -> Result<Page> {
        Ok(Page {
            items: self.jobs.borrow().clone(),
            cursor: None,
        })
    }
    async fn create(&self, v: Value) -> Result<()> {
        self.jobs.borrow_mut().push(v);
        Ok(())
    }
    async fn replace(&self, prior: &Value, value: Value, condition: Condition) -> Result<()> {
        let mut rows = self.jobs.borrow_mut();
        let current = rows.iter_mut().find(|v| v["id"] == prior["id"]).unwrap();
        assert_eq!(current, prior);
        match condition {
            Condition::Claim { .. } => assert_eq!(value["state"], "leased"),
            Condition::Leased { .. } => assert_eq!(prior["state"], "leased"),
            _ => panic!("missing durable condition"),
        }
        *current = value;
        if current["state"] == "completed" && self.lost_ack.replace(false) {
            return Err(Error::external("lost reply"));
        }
        Ok(())
    }
}

struct Wake;
impl Notifications for Wake {
    async fn available(&self, _: Value) -> Result<()> {
        Ok(())
    }
}
type Jobs = Queue<Records, Wake, Box<dyn Fn() -> String>, fn() -> String>;
fn queue() -> Jobs {
    Queue::new(
        Records::default(),
        Wake,
        Box::new(|| "2026-01-01T00:00:00.000Z".into()),
        || "token".into(),
    )
}
fn enqueue(q: &Jobs, cell: &str, kind: &str, max: u64) -> String {
    let row = run(q.enqueue(
        &json!({"cellId":cell,"idempotencyKey":kind,"type":kind,"maxAttempts":max,
        "payload":{"workspaceId":"ws","attemptId":"deploy","buildId":"build"}}),
    ))
    .unwrap();
    row["id"].as_str().unwrap().into()
}
struct Fixture<'a> {
    store: &'a Records,
    trace: RefCell<Vec<String>>,
    fail: Vec<&'static str>,
    expired: Option<&'a Cell<bool>>,
    state: &'static str,
    work: Vec<&'static str>,
}
impl<'a> Fixture<'a> {
    fn new(q: &'a Jobs) -> Self {
        Self {
            store: q.store(),
            trace: RefCell::default(),
            fail: vec![],
            expired: None,
            state: "published",
            work: vec![],
        }
    }
    fn poll(&self, name: &str) -> Result<Option<Value>> {
        self.trace.borrow_mut().push(name.into());
        if self.fail.contains(&name) {
            return Err(Error::external(name));
        }
        Ok(self.work.contains(&name).then(|| json!(name)))
    }
    fn calls(&self) -> Vec<String> {
        self.trace.take()
    }
}
impl Host<Records> for Fixture<'_> {
    async fn preparation(&self, worker: &str) -> Result<Option<Value>> {
        assert_eq!(worker, "worker");
        self.poll("prep")
    }
    async fn repair(&self, kind: Repair) -> Result<()> {
        self.poll(&format!("{kind:?}"))?;
        Ok(())
    }
    async fn audit(&self, cell: &str, action: &'static str) -> Result<()> {
        assert_eq!(cell, "cell");
        self.poll(action)?;
        Ok(())
    }
    async fn commerce(&self, _: &str) -> Result<Option<Value>> {
        self.poll("commerce")
    }
    async fn maintain_websites(&self) -> Result<()> {
        self.poll("maintain")?;
        Ok(())
    }
    async fn process_asset(&self, _: &str) -> Result<Option<Value>> {
        self.poll("asset")
    }
    async fn execute_website(
        &self,
        kind: Website,
        workspace: &str,
        target: &str,
        lease: &ObservedLease<'_, Records>,
    ) -> Result<Value> {
        let current = lease.record_for(self.store).unwrap();
        assert_eq!(current["leaseExpiresAt"], "2026-01-01T00:02:00.000Z");
        assert_eq!(workspace, "ws");
        assert_eq!(
            target,
            match kind {
                Website::Deploy => "deploy",
                Website::Build => "build",
            }
        );
        if let Some(clock) = self.expired {
            clock.set(true);
        }
        self.poll(target)?;
        Ok(json!({"state":self.state}))
    }
}
fn options() -> Consumers {
    Consumers {
        preparation: false,
        commerce: false,
        deployment: false,
        build: false,
        repairs: vec![],
    }
}
fn websites() -> Dispatcher {
    Dispatcher::new(
        "cell",
        Consumers {
            deployment: true,
            build: true,
            ..options()
        },
    )
    .unwrap()
}

#[test]
fn preparation_and_commerce_rotate_without_starving_assets() {
    let q = queue();
    let mut host = Fixture::new(&q);
    host.work = vec!["prep", "asset", "commerce"];
    let d = Dispatcher::new(
        "cell",
        Consumers {
            preparation: true,
            commerce: true,
            ..options()
        },
    )
    .unwrap();
    for next in ["prep", "commerce", "prep", "asset", "prep", "commerce"] {
        assert_eq!(run(d.run(&q, &host, "worker")).unwrap(), Some(json!(next)));
    }
    assert_eq!(
        host.calls(),
        ["prep", "commerce", "prep", "asset", "prep", "commerce"]
    );
    host.work.clear();
    assert_eq!(run(d.run(&q, &host, "worker")).unwrap(), None);
    assert_eq!(host.calls(), ["prep", "asset", "commerce"]);
}

#[test]
fn deferred_preparation_keeps_first_error_or_returns_successful_alternate() {
    let q = queue();
    let mut host = Fixture::new(&q);
    let d = Dispatcher::new(
        "cell",
        Consumers {
            preparation: true,
            ..options()
        },
    )
    .unwrap();
    let audit = "content.preparation.worker_deferred";
    host.fail = vec!["prep", "asset", audit];
    for first in ["prep", "asset"] {
        assert_eq!(run(d.run(&q, &host, "worker")).unwrap_err().message, first);
    }
    assert_eq!(
        host.calls(),
        ["prep", audit, "asset", "asset", "prep", audit]
    );
    host.fail = vec!["prep"];
    host.work = vec!["asset"];
    assert_eq!(
        run(d.run(&q, &host, "worker")).unwrap(),
        Some(json!("asset"))
    );
    assert_eq!(host.calls(), ["prep", audit, "asset"]);
}

#[test]
fn recovery_precedes_work_and_requires_durable_diagnostics() {
    let q = queue();
    let mut host = Fixture::new(&q);
    let d = Dispatcher::new(
        "cell",
        Consumers {
            repairs: vec![Repair::Usage, Repair::Output, Repair::Upload],
            ..options()
        },
    )
    .unwrap();
    host.fail = vec!["Upload", "Output", "Usage"];
    run(d.run(&q, &host, "worker")).unwrap();
    assert_eq!(
        host.calls(),
        [
            "Upload",
            "upload.queue_repair_deferred",
            "Output",
            "storage.output_repair_deferred",
            "Usage",
            "usage.settlement_retry_deferred",
            "asset"
        ]
    );
    host.fail.push("upload.queue_repair_deferred");
    assert!(run(d.run(&q, &host, "worker")).is_err());
    assert_eq!(host.calls(), ["Upload", "upload.queue_repair_deferred"]);
}

#[test]
fn deployment_precedes_build_and_respects_cell_and_current_lease() {
    let q = queue();
    let host = Fixture::new(&q);
    let foreign = enqueue(&q, "elsewhere", "website.deploy", 2);
    let build = enqueue(&q, "cell", "website.build", 2);
    let deploy = enqueue(&q, "cell", "website.deploy", 2);
    let d = websites();
    for (key, id) in [("attempt", deploy), ("build", build)] {
        assert_eq!(
            run(d.run(&q, &host, "worker")).unwrap().unwrap()[key]["state"],
            "published"
        );
        assert_eq!(run(q.get(&id)).unwrap().unwrap()["state"], "completed");
    }
    assert_eq!(host.calls(), ["maintain", "deploy", "maintain", "build"]);
    assert_eq!(run(q.get(&foreign)).unwrap().unwrap()["state"], "queued");
}

#[test]
fn ambiguous_attempts_retain_original_identity_and_wait_thirty_seconds() {
    for state in ["unknown", "verifying", "busy"] {
        let q = queue();
        let mut host = Fixture::new(&q);
        host.state = state;
        let id = enqueue(&q, "cell", "website.deploy", 2);
        let d = websites();
        assert_eq!(
            run(d.run(&q, &host, "worker")).unwrap().unwrap()["attempt"]["state"],
            state
        );
        let row = run(q.get(&id)).unwrap().unwrap();
        assert_eq!(row["state"], "retry_scheduled");
        assert_eq!(row["availableAt"], "2026-01-01T00:00:30.000Z");
        assert_eq!(row["lastError"]["code"], "website_reconciliation_pending");
        assert_eq!(row["payload"]["attemptId"], "deploy");
        assert!(run(d.run(&q, &host, "worker")).unwrap().is_none());
        assert_eq!(host.calls(), ["maintain", "deploy", "maintain", "asset"]);
    }
}

#[test]
fn failed_execution_obeys_retry_budget_and_loss_of_ack_does_not_reopen_job() {
    for (kind, fail, delay, code) in [
        ("website.build", "build", "01", "website_worker_failed"),
        (
            "website.deploy",
            "deploy",
            "30",
            "website_deployment_pending",
        ),
    ] {
        for attempts in [1, 2] {
            let q = queue();
            let mut host = Fixture::new(&q);
            host.fail = vec![fail];
            let id = enqueue(&q, "cell", kind, attempts);
            assert_eq!(
                run(websites().run(&q, &host, "worker"))
                    .unwrap_err()
                    .message,
                fail
            );
            let row = run(q.get(&id)).unwrap().unwrap();
            assert_eq!(row["lastError"]["code"], code);
            if attempts == 1 {
                assert_eq!(row["state"], "dead_lettered");
            } else {
                assert_eq!(row["availableAt"], format!("2026-01-01T00:00:{delay}.000Z"));
            }
        }
    }
    let q = queue();
    let host = Fixture::new(&q);
    let id = enqueue(&q, "cell", "website.deploy", 2);
    q.store().lost_ack.set(true);
    assert!(run(websites().run(&q, &host, "worker")).is_err());
    assert_eq!(run(q.get(&id)).unwrap().unwrap()["state"], "completed");
    assert!(run(websites().run(&q, &host, "worker")).unwrap().is_none());
    assert_eq!(host.calls(), ["maintain", "deploy", "maintain", "asset"]);
}

#[test]
fn expiry_during_execution_fences_both_completion_and_retry() {
    let expired = std::rc::Rc::new(Cell::new(false));
    let clock = expired.clone();
    let q: Jobs = Queue::new(
        Records::default(),
        Wake,
        Box::new(move || {
            if clock.get() {
                "2026-01-01T00:02:00.000Z".into()
            } else {
                "2026-01-01T00:00:00.000Z".into()
            }
        }),
        || "token".into(),
    );
    let mut host = Fixture::new(&q);
    host.expired = Some(&expired);
    let id = enqueue(&q, "cell", "website.deploy", 2);
    assert!(run(websites().run(&q, &host, "worker")).is_err());
    let row = run(q.get(&id)).unwrap().unwrap();
    assert_eq!(row["state"], "leased");
    assert_eq!(row["attempt"], 1);
    assert_eq!(host.calls(), ["maintain", "deploy"]);
}
