use super::*;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

struct Server {
    endpoint: String,
    received: Option<oneshot::Receiver<()>>,
    release: Option<mpsc::Sender<()>>,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
fn request(stream: &mut TcpStream) -> (String, Value) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut header = Vec::new();
    let mut byte = [0];
    while !header.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
        assert!(header.len() < 64 * 1024);
    }
    let header = String::from_utf8(header).unwrap();
    let length = header
        .lines()
        .find_map(|s| {
            s.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|s| s.trim().parse::<usize>().unwrap())
        })
        .unwrap();
    assert!(length < 64 * 1024);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (header, serde_json::from_slice(&body).unwrap())
}
impl Server {
    fn new(status: u16, gated: bool) -> Self {
        Self::response(status, gated, None)
    }
    fn response(status: u16, gated: bool, body: Option<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (accepted, received) = oneshot::channel();
        let mut accepted = Some(accepted);
        let (release, wait) = mpsc::channel();
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        captured.lock().unwrap().push(request(&mut stream));
                        if let Some(notify) = accepted.take() {
                            let _ = notify.send(());
                        }
                        if gated {
                            let _ = wait.recv_timeout(Duration::from_secs(5));
                        }
                        let response = if let Some(body) = body.as_ref() {
                            body.clone()
                        } else if status == 200 {
                            json!({"stopReason":"end_turn","output":{"message":{"role":"assistant","content":[{"text":"Actual local answer"}]}}})
                        } else {
                            json!({"message":"Synthetic local service result"})
                        };
                        let body = serde_json::to_vec(&response).unwrap();
                        let code = if status == 403 {
                            "AccessDeniedException"
                        } else {
                            "InternalServerException"
                        };
                        let header = format!(
                            "HTTP/1.1 {status} local\r\nContent-Type: application/json\r\nx-amzn-errortype: {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("Local service listener: {e}"),
                }
            }
        });
        Self {
            endpoint,
            received: Some(received),
            release: Some(release),
            requests,
            stop,
            thread: Some(thread),
        }
    }
    fn builder(&self) -> sdk::config::Builder {
        sdk::config::Builder::new()
            .behavior_version(sdk::config::BehaviorVersion::latest())
            .region(sdk::config::Region::new("us-east-2"))
            .endpoint_url(&self.endpoint)
            .credentials_provider(aws_credential_types::Credentials::new(
                "SYNTHETIC",
                "SYNTHETIC",
                None,
                None,
                "fixture",
            ))
            .retry_config(sdk::config::retry::RetryConfig::standard().with_max_attempts(3))
    }
    fn allow(&mut self) {
        let _ = self.release.take().unwrap().send(());
    }
    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        self.stop.store(true, Ordering::SeqCst);
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
fn input() -> ConverseInputBuilder {
    ConverseInputBuilder::default()
        .model_id("owned.model:v1")
        .messages(
            sdk::types::Message::builder()
                .role(sdk::types::ConversationRole::User)
                .content(sdk::types::ContentBlock::Text(
                    "Actual caller-owned content".into(),
                ))
                .build()
                .unwrap(),
        )
        .request_metadata("operation", "offline-contract")
}

#[tokio::test]
async fn sdk_sends_the_original_typed_input_and_keeps_the_actual_response() {
    let server = Server::new(200, false);
    let client = Converse::owned(server.builder());
    let response = client.send(input(), Duration::from_secs(5)).await.unwrap();
    assert_eq!(response.stop_reason().as_str(), "end_turn");
    assert_eq!(
        response.output().unwrap().as_message().unwrap().content()[0]
            .as_text()
            .unwrap(),
        "Actual local answer"
    );
    client.close().await;
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let (header, body) = &requests[0];
    assert!(
        header.starts_with("POST /model/owned.model%3Av1/converse HTTP/1.1\r\n"),
        "{header}"
    );
    assert!(
        header
            .to_ascii_lowercase()
            .contains("authorization: aws4-hmac-sha256")
    );
    assert!(header.contains("/us-east-2/bedrock/aws4_request"));
    assert_eq!(
        *body,
        json!({"messages":[{"role":"user","content":[{"text":"Actual caller-owned content"}]}],"requestMetadata":{"operation":"offline-contract"}})
    );
}
#[tokio::test]
async fn owned_transport_cannot_retry_a_possible_billed_server_failure() {
    let server = Server::new(500, false);
    let client = Converse::owned(server.builder());
    let error = client
        .send(input(), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(error.kind, FailureKind::Sdk);
    assert_eq!(error.http_status, Some(500));
    assert_eq!(
        error.service_code.as_deref(),
        Some("InternalServerException")
    );
    client.close().await;
    assert_eq!(server.count(), 1);
}
#[tokio::test]
async fn closing_drains_the_same_accepted_result_and_rejects_new_io_immediately() {
    let mut server = Server::new(200, true);
    let client = Converse::owned(server.builder());
    let call = client.send(input(), Duration::from_secs(5));
    server.received.take().unwrap().await.unwrap();
    let closing = client.close();
    tokio::pin!(closing);
    let other = client.clone().close();
    tokio::pin!(other);
    assert_eq!(
        client
            .send(input(), Duration::from_secs(5))
            .await
            .unwrap_err()
            .kind,
        FailureKind::Closed
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(10), closing.as_mut())
            .await
            .is_err()
    );
    server.allow();
    assert_eq!(call.await.unwrap().stop_reason().as_str(), "end_turn");
    closing.await;
    other.await;
    assert_eq!(server.count(), 1);
}
#[tokio::test]
async fn dropping_a_waiter_does_not_abort_or_forget_its_accepted_request() {
    let mut server = Server::new(200, true);
    let client = Converse::owned(server.builder());
    let call = client.send(input(), Duration::from_secs(5));
    server.received.take().unwrap().await.unwrap();
    drop(call);
    let closing = client.close();
    tokio::pin!(closing);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), closing.as_mut())
            .await
            .is_err()
    );
    server.allow();
    closing.await;
    assert_eq!(server.count(), 1);
}
#[tokio::test]
async fn a_timed_out_accepted_call_has_no_confirmed_remote_outcome_and_is_not_resent() {
    let mut server = Server::new(200, true);
    let client = Converse::owned(server.builder());
    let call = client.send(input(), Duration::from_secs(1));
    server.received.take().unwrap().await.unwrap();
    let error = call.await.unwrap_err();
    assert_eq!(error.kind, FailureKind::Timeout);
    assert_eq!(error.http_status, None);
    client.close().await;
    server.allow();
    assert_eq!(server.count(), 1);
}
#[tokio::test]
async fn the_caller_owned_client_remains_usable_after_adapter_close() {
    let server = Server::new(200, false);
    let sdk = sdk::Client::from_conf(server.builder().build());
    let client = Converse::shared(sdk.clone());
    client.send(input(), Duration::from_secs(5)).await.unwrap();
    client.close().await;
    assert_eq!(
        input()
            .send_with(&sdk)
            .await
            .unwrap()
            .stop_reason()
            .as_str(),
        "end_turn"
    );
    assert_eq!(server.count(), 2);
}
#[tokio::test]
async fn invalid_deadlines_and_closed_admission_do_not_start_a_request() {
    let server = Server::new(403, false);
    let client = Converse::owned(server.builder());
    assert_eq!(
        client.send(input(), Duration::ZERO).await.unwrap_err().kind,
        FailureKind::Configuration
    );
    assert_eq!(
        client.send(input(), Duration::MAX).await.unwrap_err().kind,
        FailureKind::Configuration
    );
    let closing = client.close();
    assert_eq!(
        client
            .send(input(), Duration::from_secs(1))
            .await
            .unwrap_err()
            .kind,
        FailureKind::Closed
    );
    closing.await;
    assert_eq!(server.count(), 0);
}
#[tokio::test]
async fn sdk_schema_failure_retains_actual_wire_evidence_without_becoming_success() {
    let body = json!({"stopReason":"end_turn","output":{"message":{"role":"assistant","content":[]},"unknownVariant":"actual opaque wire data"}});
    let server = Server::response(200, false, Some(body.clone()));
    let client = Converse::owned(server.builder());
    let error = client
        .send(input(), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(error.kind, FailureKind::Sdk);
    assert_eq!(error.http_status, Some(200));
    let observed = error.observed_response.unwrap();
    assert_eq!(observed.status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(observed.body()).unwrap(),
        body
    );
    assert!(!format!("{observed:?}").contains("actual opaque wire data"));
    client.close().await;
    assert_eq!(server.count(), 1);
}

#[derive(Debug)]
struct SignedWitness;
impl aws_smithy_runtime_api::client::interceptors::Intercept for SignedWitness {
    fn name(&self) -> &'static str {
        "OfflineSigningWitness"
    }
    fn modify_before_signing(
        &self,
        context: &mut aws_smithy_runtime_api::client::interceptors::context::BeforeTransmitInterceptorContextMut<'_>,
        _: &aws_smithy_runtime_api::client::runtime_components::RuntimeComponents,
        _: &mut aws_smithy_types::config_bag::ConfigBag,
    ) -> std::result::Result<(), aws_smithy_runtime_api::box_error::BoxError> {
        context
            .request_mut()
            .headers_mut()
            .insert("x-amz-offline-witness", "actual-before-signing");
        Ok(())
    }
}
#[tokio::test]
async fn per_call_interceptor_runs_before_real_signing_and_success_keeps_wire_evidence() {
    let server = Server::new(200, false);
    let client = Converse::owned(server.builder());
    let reply = client
        .send_observed(
            input(),
            Duration::from_secs(5),
            vec![SharedInterceptor::new(SignedWitness)],
        )
        .await
        .unwrap();
    assert_eq!(reply.output.stop_reason().as_str(), "end_turn");
    let wire = reply.response.unwrap();
    let value: Value = serde_json::from_slice(wire.body()).unwrap();
    assert_eq!(
        value["output"]["message"]["content"][0]["text"],
        "Actual local answer"
    );
    client.close().await;
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let header = requests[0].0.to_ascii_lowercase();
    assert!(header.contains("x-amz-offline-witness: actual-before-signing"));
    let authorization = header
        .lines()
        .find(|line| line.starts_with("authorization:"))
        .unwrap();
    assert!(
        authorization.contains("x-amz-offline-witness"),
        "The actual signature must include the interceptor-added header"
    );
}
