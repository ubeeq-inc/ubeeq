#![cfg(feature = "management")]
use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
    types::{AttributeValue as A, ConditionCheck, Put, TransactWriteItem},
};
use serde_json::Value;
use std::{env, process::Command};
use ubeeq_aws_commerce::Store;
use ubeeq_commerce::{Error, management::Manager, mapping::Actor};

#[tokio::test]
#[ignore = "run adapters/aws/scripts/verify-commerce-offer.mjs with DynamoDB Local"]
async fn host_writes_are_conditional_on_the_reviewed_generation() {
    let port = env::var("REVIEW_PORT").unwrap().parse::<u16>().unwrap();
    let table = env::var("REVIEW_TABLE").unwrap();
    assert!(table.starts_with("rust-offer-review-"));
    let endpoint = format!("http://127.0.0.1:{port}");
    assert_eq!(
        env::var("TEST_DYNAMODB_ENDPOINT")
            .unwrap()
            .trim_end_matches('/'),
        endpoint
    );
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
            .endpoint_url(endpoint)
            .build(),
    );
    let store = Store::new(
        client.clone(),
        &table,
        "tenant",
        &"x".repeat(32),
        "PK",
        "SK",
    )
    .unwrap();
    let manager = Manager::authorize(
        Actor {
            deployment: "tenant",
            owner: "writer",
            subject: "editor",
        },
        |a| a.owner == "writer" && a.subject == "editor",
    )
    .unwrap();
    assert!(store.review_offer(&manager, "v1").await.unwrap().is_none());
    let (review, condition) = store.review_offer(&manager, "v2").await.unwrap().unwrap();
    let expected: Value = serde_json::from_str(&env::var("REVIEW_EXPECTED").unwrap()).unwrap();
    assert_eq!(review.snapshot, expected);
    assert!(review.assets.is_empty());
    let write = |guard: ConditionCheck, id: &str| {
        let put = Put::builder()
            .table_name(&table)
            .item("PK", A::S("REVIEW".into()))
            .item("SK", A::S(id.into()))
            .build()
            .unwrap();
        client
            .transact_write_items()
            .transact_items(TransactWriteItem::builder().condition_check(guard).build())
            .transact_items(TransactWriteItem::builder().put(put).build())
            .send()
    };
    let actor = || Actor {
        deployment: "tenant",
        owner: "writer",
        subject: "editor",
    };
    for denied in [
        Actor {
            deployment: "foreign",
            ..actor()
        },
        Actor {
            owner: "",
            ..actor()
        },
        Actor {
            subject: "",
            ..actor()
        },
    ] {
        assert_eq!(
            store.published_offer_options(denied).await.unwrap_err(),
            Error::ForeignScope
        );
    }
    let (options, catalogue) = store.published_offer_options(actor()).await.unwrap();
    assert_eq!(
        options,
        vec![
            serde_json::json!({"id":"v2","title":"Monthly","currency":"USD","amountMinor":1250,"environment":"sandbox","version":2})
        ]
    );
    assert_eq!(catalogue, condition);
    assert!(
        store
            .published_offer_options(Actor {
                owner: "another",
                ..actor()
            })
            .await
            .unwrap()
            .0
            .is_empty()
    );
    // A different deployment can initialize on the same physical table.
    // Its first insertion invalidates its former empty inventory only.
    let other = Store::new(client.clone(), &table, "empty", &"x".repeat(32), "PK", "SK").unwrap();
    let other_actor = || Actor {
        deployment: "empty",
        ..actor()
    };
    let (nothing, absent) = other.published_offer_options(other_actor()).await.unwrap();
    assert!(nothing.is_empty());
    write(absent.clone(), "empty").await.unwrap();
    other
        .transaction(|tx| {
            let mut row = expected["offer"].clone();
            row["deploymentId"] = serde_json::json!("empty");
            ubeeq_commerce::Transaction::insert(tx, "offer", &row, None)
        })
        .await
        .unwrap();
    assert!(
        write(absent, "stale-empty")
            .await
            .unwrap_err()
            .into_service_error()
            .is_transaction_canceled_exception()
    );
    let (fresh, active) = other.published_offer_options(other_actor()).await.unwrap();
    assert_eq!(fresh, options);
    write(active, "initialized").await.unwrap();
    write(condition.clone(), "accepted").await.unwrap();
    let (_, again) = store.review_offer(&manager, "v2").await.unwrap().unwrap();
    assert_eq!(again, condition);
    assert!(
        Command::new("node")
            .arg("../../../adapters/aws/scripts/verify-commerce-offer.mjs")
            .arg("disable")
            .status()
            .unwrap()
            .success()
    );
    let failure = write(condition, "stale")
        .await
        .unwrap_err()
        .into_service_error();
    assert!(failure.is_transaction_canceled_exception());
    let stale = client
        .get_item()
        .table_name(&table)
        .key("PK", A::S("REVIEW".into()))
        .key("SK", A::S("stale".into()))
        .consistent_read(true)
        .send()
        .await
        .unwrap();
    assert!(stale.item.is_none());
    assert!(matches!(
        store.review_offer(&manager, "v2").await,
        Err(Error::AccountUnavailable)
    ));
}
