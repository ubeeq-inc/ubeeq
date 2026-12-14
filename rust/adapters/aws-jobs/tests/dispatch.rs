//! Run via adapters/aws/test/worker-dispatch.rust.mjs with DynamoDB Local.
use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
};
use serde_json::{Value, json};
use ubeeq_aws_jobs::DynamoJobs;
use ubeeq_durable_jobs::{
    Notifications, ObservedLease, Queue, Result,
    worker::{Consumers, Dispatcher, Host, Repair, Website},
};

struct Fixture<'a>(&'a DynamoJobs);
struct Wake;
impl Notifications for Wake {
    async fn available(&self, detail: Value) -> Result<()> {
        assert_eq!(detail["type"], "website.deploy");
        Ok(())
    }
}
impl Host<DynamoJobs> for Fixture<'_> {
    async fn preparation(&self, _: &str) -> Result<Option<Value>> {
        unreachable!()
    }
    async fn commerce(&self, _: &str) -> Result<Option<Value>> {
        unreachable!()
    }
    async fn audit(&self, _: &str, _: &'static str) -> Result<()> {
        unreachable!()
    }
    async fn repair(&self, _: Repair) -> Result<()> {
        unreachable!()
    }
    async fn process_asset(&self, _: &str) -> Result<Option<Value>> {
        unreachable!()
    }
    async fn maintain_websites(&self) -> Result<()> {
        Ok(())
    }
    async fn execute_website(
        &self,
        kind: Website,
        workspace: &str,
        target: &str,
        lease: &ObservedLease<'_, DynamoJobs>,
    ) -> Result<Value> {
        assert_eq!(workspace, "workspace");
        assert_eq!(lease.record_for(self.0).unwrap()["cellId"], "local");
        let guard = self.0.lease_guard(lease)?;
        self.0
            .client()
            .transact_write_items()
            .transact_items(guard)
            .send()
            .await
            .unwrap();
        match kind {
            Website::Deploy => {
                assert_eq!(target, "attempt");
                Ok(json!({"state":"unknown"}))
            }
            Website::Build => {
                assert_eq!(target, "build");
                Ok(json!({"id":"build"}))
            }
        }
    }
}
#[tokio::test]
#[ignore = "requires disposable jobs created by the local Node fixture"]
async fn dispatch_original_records() {
    let endpoint = std::env::var("TEST_DYNAMODB_ENDPOINT").unwrap();
    let port = endpoint
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let table = std::env::var("TEST_DISPATCH_TABLE").unwrap();
    assert!(table.starts_with("dispatch-test-"));
    let client = Client::from_conf(
        aws_sdk_dynamodb::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-2"))
            .credentials_provider(Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                None,
                None,
                "local",
            ))
            .endpoint_url(format!("http://127.0.0.1:{port}"))
            .build(),
    );
    let queue = Queue::new(
        DynamoJobs::new(client, table).unwrap(),
        Wake,
        || "2026-01-01T00:00:00.000Z".into(),
        || "fixture".into(),
    );
    let host = Fixture(queue.store());
    let dispatcher = Dispatcher::new(
        "local",
        Consumers {
            preparation: false,
            commerce: false,
            build: true,
            deployment: true,
            repairs: vec![],
        },
    )
    .unwrap();
    let first = dispatcher
        .run(&queue, &host, "worker")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first["attempt"]["state"], "unknown");
    let second = dispatcher
        .run(&queue, &host, "worker")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second["build"]["id"], "build");
}
