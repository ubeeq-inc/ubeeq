use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
};
use ubeeq_aws_jobs::notifications::AwsWakeups;
use ubeeq_durable_jobs::Notifications;
fn provider(fail_sqs: bool) -> (String, std::thread::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..if fail_sqs { 1 } else { 2 } {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 1024];
            let (target, body) = loop {
                let n = socket.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                    let h = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    let length = h
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        let target = h
                            .lines()
                            .find_map(|l| l.strip_prefix("x-amz-target:"))
                            .unwrap()
                            .trim()
                            .to_owned();
                        break (
                            target,
                            serde_json::from_slice::<Value>(&bytes[end + 4..end + 4 + length])
                                .unwrap(),
                        );
                    }
                }
            };
            let is_sqs = target.ends_with(".sendmessage");
            requests.push((target, body));
            let (status, body) = if fail_sqs {
                (
                    500,
                    json!({"__type":"ServiceUnavailableException","message":"scripted wake failure"}),
                )
            } else if is_sqs {
                (
                    200,
                    json!({"MessageId":"fixture","MD5OfMessageBody":"ec0154d3b3bbaf6b9e6c33cf08e801a8"}),
                )
            } else {
                (
                    200,
                    json!({"Entries":[{"EventId":"fixture-event"}],"FailedEntryCount":0}),
                )
            };
            let body = body.to_string();
            write!(socket,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
        requests
    });
    (endpoint, server)
}
fn wake(endpoint: &str) -> AwsWakeups {
    use aws_sdk_dynamodb::config::{BehaviorVersion, Credentials, Region, retry::RetryConfig};
    let credentials = Credentials::new("SYNTHETIC", "SYNTHETIC", None, None, "fixture");
    let sqs = aws_sdk_sqs::Client::from_conf(
        aws_sdk_sqs::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-2"))
            .credentials_provider(credentials.clone())
            .endpoint_url(endpoint)
            .retry_config(RetryConfig::standard().with_max_attempts(1))
            .build(),
    );
    let events = aws_sdk_eventbridge::Client::from_conf(
        aws_sdk_eventbridge::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-2"))
            .credentials_provider(credentials)
            .endpoint_url(endpoint)
            .retry_config(RetryConfig::standard().with_max_attempts(1))
            .build(),
    );
    AwsWakeups::new(
        sqs,
        format!("{endpoint}/000000000000/jobs"),
        Some((events, "events".into())),
    )
    .unwrap()
}
#[tokio::test]
async fn actual_sdk_wakes_sqs_then_eventbridge_with_the_original_detail_bytes() {
    let (endpoint, server) = provider(false);
    wake(&endpoint)
        .available(json!({"id":"job","type":"kind","cellId":"cell"}))
        .await
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].0.ends_with(".sendmessage"));
    assert!(requests[1].0.ends_with(".putevents"));
    assert_eq!(
        requests[0].1["MessageBody"],
        r#"{"id":"job","type":"kind","cellId":"cell"}"#
    );
    assert_eq!(
        requests[1].1["Entries"][0],
        json!({"EventBusName":"events","Source":"ubeeq.jobs","DetailType":"job.available","Detail":requests[0].1["MessageBody"]})
    );
}
#[tokio::test]
async fn rejected_sqs_wake_does_not_advance_to_the_event_bus() {
    let (endpoint, server) = provider(true);
    let error = wake(&endpoint)
        .available(json!({"id":"job","type":"kind","cellId":"cell"}))
        .await
        .unwrap_err();
    assert_eq!(error.name, "ServiceUnavailableException");
    assert_eq!(error.message, "scripted wake failure");
    assert_eq!(server.join().unwrap().len(), 1);
}
