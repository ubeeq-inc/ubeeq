use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
    types::AttributeValue as A,
};
use serde_json::json;
use std::{env, time::Duration};
use ubeeq_aws_commerce::Store;
use ubeeq_commerce::{Error, Transaction, member::Repository};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run with adapters/aws/scripts/verify-commerce-storage-lock.mjs and DynamoDB Local"]
async fn storage_lock() {
    let port = env::var("LOCK_PORT").unwrap().parse::<u16>().unwrap();
    let table = env::var("LOCK_TABLE").unwrap();
    assert!(table.starts_with("rust-commerce-lock-"));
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
    let store = Store::new(
        client.clone(),
        &table,
        "tenant",
        &"x".repeat(32),
        "PK",
        "SK",
    )
    .unwrap();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let (mut repo,locks)=store.storage_repository(runtime.clone());
        let offer=json!({"ownerId":"writer","deploymentId":"tenant","environment":"sandbox"});
        let mut other=offer.clone();
        other["deploymentId"]=json!("elsewhere");
        assert!(matches!(locks.acquire(&other),Err(Error::ForeignScope)));
        #[cfg(feature = "management")]
        {
            use ubeeq_commerce::discord::{Locks, Lease};
            let owner = format!("discord-role-{}", "a".repeat(64));
            assert!(matches!(locks.acquire_role("writer"), Err(Error::ForeignScope)));
            if env::var("LOCK_PHASE").unwrap()=="role-busy" {
                assert!(matches!(locks.acquire_role(&owner),Err(Error::StaleRevision)));
                return;
            }
            let role = locks.acquire_role(&owner).unwrap();
            role.verify().unwrap();
            let (_, second) = store.storage_repository(runtime.clone());
            assert!(matches!(second.acquire_role(&owner),Err(Error::StaleRevision)));
            drop(role);
        }
        if env::var("LOCK_PHASE").unwrap()=="busy" {
            assert!(matches!(locks.acquire(&offer),Err(Error::StaleRevision)));
            other["deploymentId"]=json!("tenant");
            other["ownerId"]=json!("second");
            drop(locks.acquire(&other).unwrap());
            return;
        }
        let guard=locks.acquire(&offer).unwrap();
        let (_,second)=store.storage_repository(runtime.clone());
        assert!(matches!(second.acquire(&offer),Err(Error::StaleRevision)));
        let lock=|| {
            let rows=runtime.block_on(client.query().table_name(&table)
                .key_condition_expression("PK=:p AND begins_with(SK,:s)")
                .expression_attribute_values(":p",A::S("COMMERCE#tenant".into()))
                .expression_attribute_values(":s",A::S("LOCK#".into()))
                .consistent_read(true).send()).unwrap();
            assert_eq!(rows.items().len(),1);
            rows.items()[0].clone()
        };
        let first=lock();
        std::thread::sleep(Duration::from_secs(17));
        let renewed=lock();
        assert_eq!(first["token"],renewed["token"]);
        assert!(first["expires"].as_n().unwrap()<renewed["expires"].as_n().unwrap());
        let row=|id:&str|json!({"id":id,"ownerId":"writer","environment":"sandbox","deploymentId":"tenant"});
        repo.transaction(|tx|tx.insert("audit",&row("committed"),None)).unwrap();
        let mut replacement=renewed;
        replacement.insert("token".into(),A::S("successor".into()));
        runtime.block_on(client.put_item().table_name(&table).set_item(Some(replacement)).send()).unwrap();
        assert_eq!(repo.transaction(|_|Ok(())),Err(Error::StaleRevision));
        assert_eq!(repo.transaction(|tx|tx.insert("audit",&row("stale"),None)),Err(Error::StaleRevision));
        drop(guard);
        assert_eq!(lock()["token"].as_s().unwrap(),"successor");
    }).await.unwrap();
}
