use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region, retry::RetryConfig},
};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
};
use ubeeq_aws_commerce::Store;
use ubeeq_commerce::{Error, Transaction, member::Repository};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_sessions_interoperate() {
    let mut server = Server(
        Command::new("node")
            .arg("../../../adapters/aws/scripts/commerce-snapshot-fixture.mjs")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().parse::<u16>().unwrap();
    let client = Client::from_conf(
        aws_sdk_dynamodb::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .credentials_provider(Credentials::new(
                "RUST",
                "fixture",
                None,
                None,
                "local-test",
            ))
            .region(Region::new("us-east-2"))
            .endpoint_url(format!("http://127.0.0.1:{port}"))
            .retry_config(RetryConfig::standard().with_max_attempts(1))
            .build(),
    );
    let store = |key: &str| Store::new(client.clone(), "fixture", "test", key, "P", "S").unwrap();
    assert_eq!(
        store(&"z".repeat(32))
            .revoke_session("session.secret")
            .await,
        Err(Error::Storage)
    );
    let db = store(&"x".repeat(32));
    let row =
        |id: &str| json!({"id":id,"ownerId":"customer","deploymentId":"test","environment":"live"});
    db.revoke_session("session.invalid").await.unwrap();
    db.transaction(|tx| {
        use ubeeq_commerce::member::session::customer_subject;
        let at = time::OffsetDateTime::from_unix_timestamp(1735689600).unwrap();
        assert_eq!(
            customer_subject(tx, "session.secret", at)?.as_deref(),
            Some("subject")
        );
        assert_eq!(customer_subject(tx, "session.invalid", at)?, None);
        assert_eq!(
            customer_subject(tx, "session.secret", at + time::Duration::DAY)?,
            None
        );
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(
        db.transaction(|tx| tx.insert("audit", &row("duplicate"), Some("unique")))
            .await,
        Err(Error::StaleRevision)
    );
    assert_eq!(
        db.transaction(|tx| {
            tx.insert("audit", &row("rollback"), None)?;
            let mut changed = row("original");
            changed["ownerId"] = json!("another");
            tx.update("audit", &changed)
        })
        .await,
        Err(Error::ForeignScope)
    );
    // A real competing Node commit wins. The retry commits but loses its response.
    assert_eq!(
        db.revoke_session("session.secret").await,
        Err(Error::Storage)
    );
    db.transaction(|tx| {
        assert!(tx.get("session", "session")?.is_none());
        assert_eq!(tx.list("audit")?.len(), 2);
        assert_eq!(
            tx.get("audit", "original")?.unwrap()["notes"]
                .as_str()
                .unwrap()
                .len(),
            200000
        );
        Ok(())
    })
    .await
    .unwrap();
    db.revoke_session("session.secret").await.unwrap();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        db.repository(runtime).transaction(|tx| {
            let mut record = row("rust");
            tx.insert("audit", &record, None)?;
            record["detail"] = json!("retained");
            tx.update("audit", &record)
        })
    })
    .await
    .unwrap()
    .unwrap();
    server
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(b"verify\n")
        .unwrap();
    assert!(server.0.wait().unwrap().success());
}
