use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
};
use ubeeq_aws_jobs::DynamoJobs;
use ubeeq_durable_jobs::{Notifications, Queue, Result};
struct Wake;
impl Notifications for Wake {
    async fn available(&self, _: Value) -> Result<()> {
        panic!("No wakeup may be sent by a lease observation")
    }
}
#[tokio::test]
async fn actual_store_lease_cannot_be_reused_by_an_identical_address_foreign_store() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            let n = socket.read(&mut chunk).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    let body: Value =
                        serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                    assert_eq!(body["TableName"], "owned-jobs");
                    assert_eq!(body["ConsistentRead"], true);
                    break;
                }
            }
        }
        let body=json!({"Item":{"pk":{"S":"durableJobs#job"},"sk":{"S":"record"},"repository":{"S":"durableJobs"},"id":{"S":"job"},"revision":{"N":"3"},"value":{"M":{"id":{"S":"job"},"cellId":{"S":"cell"},"state":{"S":"leased"},"attempt":{"N":"1"},"revision":{"N":"3"},"correlationId":{"S":"worker:secret"},"leaseExpiresAt":{"S":"2026-12-10T12:05:00.000Z"}}}}}).to_string();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let client = Client::from_conf(
        aws_sdk_dynamodb::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-2"))
            .credentials_provider(Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                None,
                None,
                "fixture",
            ))
            .endpoint_url(endpoint)
            .build(),
    );
    let foreign = DynamoJobs::new(client.clone(), "owned-jobs".into()).unwrap();
    let queue = Queue::new(
        DynamoJobs::new(client, "owned-jobs".into()).unwrap(),
        Wake,
        || "2026-12-10T12:00:00.000Z".into(),
        || "unused".into(),
    );
    let lease=queue.capture_lease(&json!({"id":"job","cellId":"cell","leaseToken":"secret","attempt":1,"leaseExpiresAt":"2026-12-10T12:05:00.000Z"})).await.unwrap();
    let guard = queue
        .store()
        .lease_guard(&lease)
        .unwrap()
        .condition_check
        .unwrap();
    assert_eq!(guard.table_name(), "owned-jobs");
    assert!(guard.condition_expression().contains("#value = :prior"));
    assert!(foreign.lease_guard(&lease).is_err());
    server.join().unwrap();
}
