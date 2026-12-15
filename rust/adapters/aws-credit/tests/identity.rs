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

struct QuotaPolicy {
    current: Value,
    mutate: Option<(Client, Value)>,
}
impl ubeeq_aws_credit::quota::Policy for QuotaPolicy {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        a.cmp(b)
    }
    fn removal_lot_blockers(&self, _: &Value, _: &str) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    async fn resolve(&self, _: &str, _: Option<&str>) -> Result<Value> {
        if let Some((client, control)) = &self.mutate {
            client
                .put_item()
                .table_name("quota-usage")
                .set_item(Some(
                    serde_json::from_value::<std::collections::HashMap<String, Value>>(wire(
                        control,
                    ))
                    .unwrap()
                    .into_iter()
                    .map(|(k, v)| {
                        fn av(v: Value) -> aws_sdk_dynamodb::types::AttributeValue {
                            use aws_sdk_dynamodb::types::AttributeValue as A;
                            if let Some(s) = v["S"].as_str() {
                                A::S(s.into())
                            } else if let Some(s) = v["N"].as_str() {
                                A::N(s.into())
                            } else if let Some(a) = v["L"].as_array() {
                                A::L(a.iter().cloned().map(av).collect())
                            } else {
                                panic!("unexpected test attribute")
                            }
                        }
                        (k, av(v))
                    })
                    .collect(),
                ))
                .send()
                .await
                .unwrap();
        }
        Ok(self.current.clone())
    }
}
fn quota_policy() -> Value {
    json!({"scope":scope(),"admissionAllowed":true,"deliveryPeriod":{"key":"2026-12","start":"2026-12-01T00:00:00.000Z","end":"2027-01-01T00:00:00.000Z"},"storageLimitBytes":100,"deliveryLimitBytes":100,"guards":[{"ConditionCheck":{"TableName":"owners","Key":{"PK":"creator","SK":"CURRENT"},"ConditionExpression":"#version = :version","ExpressionAttributeNames":{"#version":"version"},"ExpressionAttributeValues":{":version":1}}}]})
}
fn quota(
    client: Client,
    policy: QuotaPolicy,
) -> ubeeq_aws_credit::quota::Quota<TestPolicy, QuotaPolicy, impl Fn() -> String> {
    ubeeq_aws_credit::quota::Quota::new(
        client,
        ubeeq_aws_credit::quota::Configuration {
            credits_table: "quota-credit".into(),
            usage_table: "quota-usage".into(),
            instance: "instance".into(),
            region: "us-east-2".into(),
        },
        TestPolicy,
        policy,
        || "2026-12-10T12:00:00.000Z".into(),
    )
    .unwrap()
}
fn removal_input() -> Value {
    json!({"creatorId":"creator","creatorCreatedAt":"2026-12-01T00:00:00.000Z","creatorBirthFingerprint":"a".repeat(64),"ownerUserId":"owner","home":{"instanceId":"instance","cellId":"cell","region":"us-east-2"},"operationId":"removal","token":"server-owned-removal-token"})
}
#[tokio::test]
async fn financial_routing_retains_control_revision_observed_before_policy() {
    use ubeeq_credit_reservations::canonical::hash;
    let control = json!({"PK":format!("QUOTA-CREATOR#{}",hash(&json!(["instance","creator"]))),"SK":"ADMISSION","entityType":"MANAGED_CREATOR_QUOTA_CONTROL","schemaVersion":1,"instanceId":"instance","creatorId":"creator","dataHomeRegion":"us-east-2","version":3,"generation":0,"state":"OPEN","history":[],"createdAt":"2026-12-10T12:00:00.000Z","updatedAt":"2026-12-10T12:00:00.000Z"});
    let (client, requests, server) = endpoint(vec![
        (200, json!({"Item":wire(&control)})),
        (200, json!({})),
    ]);
    let mut newer = control.clone();
    newer["version"] = json!(4);
    let q = quota(
        client.clone(),
        QuotaPolicy {
            current: quota_policy(),
            mutate: Some((client, newer)),
        },
    );
    let routing = q.financial_routing("creator").await.unwrap();
    assert_eq!(routing["scope"], scope());
    assert_eq!(routing["guards"].as_array().unwrap().len(), 2);
    assert_eq!(
        routing["guards"][1]["ConditionCheck"]["ExpressionAttributeValues"][":version"],
        3
    );
    let old = requests.recv().unwrap();
    assert_eq!(old["ConsistentRead"], true);
    let new = requests.recv().unwrap();
    assert_eq!(new["Item"]["version"]["N"], "4");
    server.join().unwrap();
}
#[tokio::test]
async fn financial_binding_and_removal_capture_are_owned_by_one_actual_adapter() {
    let mut replies = vec![(200, json!({})); 6];
    replies.push((200, json!({})));
    let (client, requests, server) = endpoint(replies);
    let q = quota(
        client.clone(),
        QuotaPolicy {
            current: quota_policy(),
            mutate: None,
        },
    );
    let foreign = quota(
        client,
        QuotaPolicy {
            current: quota_policy(),
            mutate: None,
        },
    );
    q.require_financial_ledger(&q.financial_binding()).unwrap();
    assert_eq!(
        foreign
            .require_financial_ledger(&q.financial_binding())
            .err()
            .unwrap()
            .message,
        "Credit delivery and quota must use the same fixed regional financial ledger."
    );
    let prepared = q.prepare_creator_removal(&removal_input()).await.unwrap();
    assert!(prepared.capture().blockers().is_empty());
    assert_eq!(prepared.capture().snapshot()["quotaRecords"], json!([]));
    assert_eq!(
        foreign
            .pin_creator_removal(&prepared)
            .await
            .err()
            .unwrap()
            .message,
        "The exact privately captured original financial inventory is required"
    );
    let calls = requests.try_iter().collect::<Vec<_>>();
    assert_eq!(calls.len(), 7);
    assert_eq!(calls[6]["TransactItems"].as_array().unwrap().len(), 2);
    assert!(
        calls[6]["TransactItems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i.get("ConditionCheck").is_some())
    );
    server.join().unwrap();
}
#[tokio::test]
async fn unknown_inventory_guard_response_cannot_mint_removal_capture() {
    let mut replies = vec![(200, json!({})); 6];
    replies.push((
        500,
        json!({"__type":"InternalServerError","message":"unknown guard reply"}),
    ));
    let (client, requests, server) = endpoint(replies);
    let q = quota(
        client,
        QuotaPolicy {
            current: quota_policy(),
            mutate: None,
        },
    );
    let error = q
        .prepare_creator_removal(&removal_input())
        .await
        .err()
        .unwrap();
    assert_eq!(error.service_code.as_deref(), Some("InternalServerError"));
    assert!(!error.conflict);
    assert_eq!(requests.try_iter().count(), 7);
    server.join().unwrap();
}

#[tokio::test]
async fn failed_quota_observations_retain_service_class_without_acceptance_evidence() {
    for code in ["InternalServerError", "TransactionCanceledException"] {
        let (client, requests, server) = endpoint(vec![(
            if code == "InternalServerError" {
                500
            } else {
                400
            },
            json!({"__type":code,"message":"synthetic failed observation"}),
        )]);
        let q = quota(
            client,
            QuotaPolicy {
                current: quota_policy(),
                mutate: None,
            },
        );
        let e = q.capture_financial_issue("creator").await.err().unwrap();
        assert_eq!(e.service_code.as_deref(), Some(code));
        assert!(
            !e.conflict,
            "A failed read is never accepting-write conflict evidence"
        );
        assert_eq!(requests.recv().unwrap()["ConsistentRead"], true);
        assert_eq!(requests.try_iter().count(), 0);
        server.join().unwrap();
    }
}

#[tokio::test]
async fn admission_captures_only_conditions_from_successful_policy_attempt() {
    use ubeeq_credit_reservations::canonical::hash;
    let control = json!({"PK":format!("QUOTA-CREATOR#{}",hash(&json!(["instance","creator"]))),"SK":"ADMISSION","entityType":"MANAGED_CREATOR_QUOTA_CONTROL","schemaVersion":1,"instanceId":"instance","creatorId":"creator","dataHomeRegion":"us-east-2","version":3,"generation":0,"state":"OPEN","history":[],"createdAt":"2026-12-10T12:00:00.000Z","updatedAt":"2026-12-10T12:00:00.000Z"});
    let mut fresh = control.clone();
    fresh["version"] = json!(4);
    let (client, requests, server) = endpoint(vec![
        (200, json!({"Item":wire(&control)})),
        (
            400,
            json!({"__type":"TransactionCanceledException","message":"contention"}),
        ),
        (200, json!({"Item":wire(&fresh)})),
        (200, json!({})),
    ]);
    let q = quota(
        client,
        QuotaPolicy {
            current: quota_policy(),
            mutate: None,
        },
    );
    let input = json!({"creatorId":"creator","operation":"upload.original"});
    let checked = q.capture_current_policy(&input).await.unwrap();
    assert_eq!(checked.decision(), &json!({"allowed":true}));
    let conditions = checked.into_conditions().unwrap();
    assert_eq!(conditions.len(), 2);
    assert_eq!(conditions[0].table_name(), "quota-usage");
    assert_eq!(
        conditions[0].expression_attribute_values().unwrap()[":version"]
            .as_n()
            .unwrap(),
        "4"
    );
    assert_eq!(conditions[1].table_name(), "owners");
    assert_eq!(
        conditions[1].expression_attribute_values().unwrap()[":version"]
            .as_n()
            .unwrap(),
        "1"
    );
    server.join().unwrap();
    let captured = requests.try_iter().collect::<Vec<_>>();
    assert_eq!(captured.len(), 4);
    let version = |i: usize| {
        captured[i]["TransactItems"][0]["ConditionCheck"]["ExpressionAttributeValues"][":version"]["N"].as_str().unwrap()
    };
    assert_eq!((version(1), version(3)), ("3", "4"));
    let transaction = captured[3]["TransactItems"].as_array().unwrap();
    assert_eq!(transaction.len(), conditions.len());
    for (check, action) in conditions.iter().zip(transaction) {
        let value = &action["ConditionCheck"];
        assert_eq!(value["TableName"], check.table_name());
        assert_eq!(value["ConditionExpression"], check.condition_expression());
        for (key, attr) in check.key() {
            assert_eq!(value["Key"][key]["S"], *attr.as_s().unwrap());
        }
    }
}

#[tokio::test]
async fn denied_policy_and_absent_reservation_never_yield_empty_grants() {
    let input =
        json!({"creatorId":"creator","operation":"upload.original","idempotencyKey":"upload"});
    for active in [false, true] {
        let mut responses = vec![(200, json!({}))];
        if active {
            responses.push((200, json!({})))
        }
        let (client, requests, server) = endpoint(responses);
        let mut current = quota_policy();
        current["admissionAllowed"] = json!(active);
        let q = quota(
            client,
            QuotaPolicy {
                current,
                mutate: None,
            },
        );
        let checked = if active {
            q.capture_current_admission(&input).await.unwrap()
        } else {
            q.capture_current_policy(&input).await.unwrap()
        };
        assert_eq!(
            checked.decision(),
            &json!({"allowed":false,"reasonCode":if active{"QUOTA_RESERVATION_UNAVAILABLE"}else{"QUOTA_ADMISSION_DENIED"}})
        );
        assert!(checked.into_conditions().is_none());
        server.join().unwrap();
        assert!(requests.try_iter().all(|r| r["ConsistentRead"] == true));
    }
}
