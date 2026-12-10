use aws_sdk_dynamodb::{
    Client,
    config::{BehaviorVersion, Credentials, Region, retry::RetryConfig},
};
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};
use ubeeq_aws_credit::{AwsLedger, Policy, scope_key};
use ubeeq_credit_reservations::{Ledger, Result};
struct TestPolicy;
impl Policy for TestPolicy {
    fn validate_lot(&self, _: &Value) -> Result<()> {
        Ok(())
    }
    fn validate_event(&self, _: &Value) -> Result<()> {
        Ok(())
    }
    fn compare_lots(&self, a: &Value, b: &Value) -> Ordering {
        a["lotId"].as_str().cmp(&b["lotId"].as_str())
    }
}
fn scope() -> Value {
    json!({"product":"REFERENCE","environment":"test","dataHomeRegion":"us-east-2","spaceId":"creator"})
}
fn event() -> Value {
    let mut e = scope();
    e.as_object_mut().unwrap().extend(json!({"eventId":"delivery","idempotencyKey":"delivery","category":"DELIVERY_BYTES_OBSERVED","quantity":10,"baseUnit":"BYTE","observedAt":"2026-12-10T12:00:00.000Z","periodKey":"2026-12","sourceSystem":"usage","referenceId":"reservation"}).as_object().unwrap().clone());
    e
}
fn attribute(v: &Value) -> Value {
    match v {
        Value::String(v) => json!({"S":v}),
        Value::Number(v) => json!({"N":v.to_string()}),
        Value::Bool(v) => json!({"BOOL":v}),
        Value::Null => json!({"NULL":true}),
        Value::Array(a) => json!({"L":a.iter().map(attribute).collect::<Vec<_>>()}),
        Value::Object(o) => {
            json!({"M":o.iter().map(|(k,v)|(k.clone(),attribute(v))).collect::<serde_json::Map<_,_>>()})
        }
    }
}
fn wire(item: &Value) -> Value {
    attribute(item)["M"].clone()
}
fn endpoint(replies: Vec<(u16, Value)>) -> (Client, mpsc::Receiver<Value>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (send, recv) = mpsc::channel();
    let worker = thread::spawn(move || {
        for (status, body) in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (header, length) = loop {
                let mut part = [0; 4096];
                let n = stream.read(&mut part).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&part[..n]);
                if let Some(i) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..i]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    break (i + 4, len);
                }
            };
            while bytes.len() < header + length {
                let mut part = [0; 4096];
                let n = stream.read(&mut part).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&part[..n]);
            }
            send.send(serde_json::from_slice(&bytes[header..header + length]).unwrap())
                .unwrap();
            let body = body.to_string();
            write!(stream,"HTTP/1.1 {status} Response\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let client = Client::from_conf(
        aws_sdk_dynamodb::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .credentials_provider(Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                None,
                None,
                "local-test",
            ))
            .region(Region::new("us-east-2"))
            .endpoint_url(url)
            .retry_config(RetryConfig::standard().with_max_attempts(1))
            .build(),
    );
    (client, recv, worker)
}
fn expected() -> Value {
    let ledger = AwsLedger::new(
        Client::from_conf(
            aws_sdk_dynamodb::config::Builder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-2"))
                .build(),
        ),
        "credits",
        TestPolicy,
    )
    .unwrap();
    ledger.prepare_usage(&scope(), &event()).unwrap()[0]["Put"]["Item"].clone()
}
#[tokio::test]
async fn actual_readback_witness_belongs_to_one_ledger_and_exact_event() {
    let (client, requests, server) = endpoint(vec![
        (200, json!({})),
        (200, json!({"Item":wire(&expected())})),
    ]);
    let ledger = AwsLedger::new(client.clone(), "credits", TestPolicy).unwrap();
    let foreign = AwsLedger::new(client, "credits", TestPolicy).unwrap();
    let proof = ledger
        .claim_usage(&scope(), &event(), vec![])
        .await
        .unwrap();
    let writes = ledger
        .usage_with_identity(&scope(), &event(), &proof)
        .unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0]["Put"]["Item"]["entityType"],
        "BILLING_USAGE_EVENT"
    );
    assert!(
        foreign
            .usage_with_identity(&scope(), &event(), &proof)
            .is_err()
    );
    let mut changed = event();
    changed["quantity"] = json!(11);
    assert!(
        ledger
            .usage_with_identity(&scope(), &changed, &proof)
            .is_err()
    );
    let tx = requests.recv().unwrap();
    assert_eq!(tx["TransactItems"].as_array().unwrap().len(), 1);
    let read = requests.recv().unwrap();
    assert_eq!(read["ConsistentRead"], true);
    assert_eq!(read["Key"]["PK"]["S"], scope_key(&scope()).unwrap());
    server.join().unwrap();
}
#[tokio::test]
async fn unknown_response_requires_exact_permanent_physical_readback() {
    for extra in [false, true] {
        let mut saved = expected();
        if extra {
            saved["expiresAt"] = json!(123);
        }
        let (client, _requests, server) = endpoint(vec![
            (
                500,
                json!({"__type":"InternalServerError","message":"lost response"}),
            ),
            (200, json!({"Item":wire(&saved)})),
        ]);
        let ledger = AwsLedger::new(client, "credits", TestPolicy).unwrap();
        let result = ledger.claim_usage(&scope(), &event(), vec![]).await;
        assert_eq!(result.is_ok(), !extra);
        server.join().unwrap();
    }
}
#[tokio::test]
async fn conditional_without_receipt_does_not_mint_witness() {
    let (client, _requests, server) = endpoint(vec![
        (
            400,
            json!({"__type":"TransactionCanceledException","message":"stale guard"}),
        ),
        (200, json!({})),
    ]);
    let ledger = AwsLedger::new(client, "credits", TestPolicy).unwrap();
    let error = ledger
        .claim_usage(&scope(), &event(), vec![])
        .await
        .err()
        .unwrap();
    assert!(error.conflict);
    server.join().unwrap();
}

#[test]
fn unsupported_profiles_cannot_create_unreadable_financial_receipts() {
    use ubeeq_credit_reservations::{Limits, Reservations};
    for limits in [
        Limits {
            lots: 26,
            transaction_items: 100,
            usage_events: 10,
        },
        Limits {
            lots: 25,
            transaction_items: 101,
            usage_events: 10,
        },
        Limits {
            lots: 25,
            transaction_items: 100,
            usage_events: 11,
        },
    ] {
        let client = Client::from_conf(
            aws_sdk_dynamodb::config::Builder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-2"))
                .build(),
        );
        assert!(
            Reservations::new(
                AwsLedger::new(client, "credits", TestPolicy).unwrap(),
                limits
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn service_transaction_conflict_does_not_broaden_credit_conditional_replay() {
    let (client, _requests, server) = endpoint(vec![(
        400,
        json!({"__type":"TransactionConflictException","message":"concurrent write"}),
    )]);
    let ledger = AwsLedger::new(client, "credits", TestPolicy).unwrap();
    let error = ledger
        .execute(vec![
            json!({"Put":{"TableName":"credits","Item":{"PK":"creator","SK":"write"}}}),
        ])
        .await
        .unwrap_err();
    assert!(!error.conflict);
    assert_eq!(
        error.service_code.as_deref(),
        Some("TransactionConflictException")
    );
    server.join().unwrap();
}
