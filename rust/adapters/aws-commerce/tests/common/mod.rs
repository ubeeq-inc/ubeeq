// Test-only clients can reach a new table on loopback only.
use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
};
use serde_json::Value;
use std::env;
use ubeeq_aws_commerce::Store;

pub fn fixtures(name: &str) -> Vec<(Store, Value)> {
    let port = env::var("COMMERCE_PORT").unwrap().parse::<u16>().unwrap();
    let table = env::var("COMMERCE_TABLE").unwrap();
    assert!(table.starts_with(&format!("rust-commerce-{name}-")));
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
    let cases: Vec<Value> = serde_json::from_str(&env::var("COMMERCE_CASES").unwrap()).unwrap();
    assert!(!cases.is_empty());
    cases
        .into_iter()
        .map(|case| {
            let store = Store::new(
                client.clone(),
                &table,
                case["deployment"].as_str().unwrap(),
                &"x".repeat(32),
                "PK",
                "SK",
            )
            .unwrap();
            (store, case)
        })
        .collect()
}
