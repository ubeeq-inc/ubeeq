#![cfg(feature = "management")]
use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
};
use serde_json::Value;
use std::env;
use time::OffsetDateTime;
use ubeeq_aws_commerce::{CollectionPreparation, Store};
use ubeeq_commerce::{Error, Result};

struct Preparation<'a> {
    store: &'a Store,
    input: &'a Value,
    eligible: bool,
    calls: usize,
}
impl CollectionPreparation for Preparation<'_> {
    fn assert_eligible(&mut self, current: &Value) -> Result<()> {
        assert_eq!(current["deploymentId"], "tenant");
        assert_eq!(current["ownerId"], "creator");
        assert_eq!(current["environment"], "sandbox");
        assert_eq!(current["offerId"], "logical");
        self.eligible = true;
        Ok(())
    }
    fn prepare(&mut self, current: &Value) -> Result<Option<Value>> {
        assert!(std::mem::take(&mut self.eligible));
        self.calls += 1;
        let (_, competing) = self
            .store
            .storage_repository(tokio::runtime::Handle::current());
        assert!(matches!(
            competing.acquire(current),
            Err(Error::StaleRevision)
        ));
        Ok(Some(self.input.clone()))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run adapters/aws/scripts/verify-commerce-access.mjs with DynamoDB Local"]
async fn managed_access() {
    let port = env::var("ACCESS_PORT").unwrap().parse::<u16>().unwrap();
    let table = env::var("ACCESS_TABLE").unwrap();
    assert!(table.starts_with("rust-commerce-access-"));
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
    let store = Store::new(client, &table, "tenant", &"x".repeat(32), "PK", "SK").unwrap();
    let fixture: Value = serde_json::from_str(&env::var("ACCESS_FIXTURE").unwrap()).unwrap();
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Handle::current();
        let now = || OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
        let mut source = Preparation {
            store: &store,
            input: &fixture["prepared"],
            eligible: false,
            calls: 0,
        };
        for field in ["access", "repeated"] {
            let result = store
                .access_with_refresh(runtime.clone(), "member", now, &mut source)
                .unwrap();
            assert_eq!(result, fixture[field]);
            source.input = &fixture["next"];
        }
        assert_eq!(source.calls, 2);
    })
    .await
    .unwrap();
}
