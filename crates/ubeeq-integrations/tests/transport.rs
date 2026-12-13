use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use ubeeq_integrations::common::*;

async fn fixture(
    response: &'static [u8],
    delay: Duration,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(stream.read(&mut request).await.unwrap() > 0);
        tokio::time::sleep(delay).await;
        let _ = stream.write_all(response).await;
    });
    (origin, task)
}

fn local(origin: &str, limit: usize) -> ReqwestTransport {
    ReqwestTransport::for_self_hosted(limit, Duration::from_secs(2), origin, true).unwrap()
}

#[tokio::test]
async fn public_transport_blocks_private_literal_and_insecure_urls_before_connecting() {
    for url in [
        "https://127.0.0.1/",
        "https://[::1]/",
        "https://169.254.169.254/latest/meta-data/",
        "http://example.com/",
        "https://user:secret@example.com/",
    ] {
        let error = ReqwestTransport::default()
            .send(HttpRequest::new(HttpMethod::Get, url))
            .await
            .unwrap_err();
        assert_eq!(error.kind, IntegrationErrorKind::PreflightBlocked);
        assert!(!error.message.contains("secret"));
    }
}

#[tokio::test]
async fn trusted_self_hosted_transport_is_bound_to_one_origin() {
    let transport = local("http://127.0.0.1:1234", 10);
    for url in [
        "http://127.0.0.1:1235/",
        "http://localhost:1234/",
        "http://127.0.0.1:1234@other.invalid/",
    ] {
        assert_eq!(
            transport
                .send(HttpRequest::new(HttpMethod::Get, url))
                .await
                .unwrap_err()
                .kind,
            IntegrationErrorKind::PreflightBlocked
        );
    }
}

#[tokio::test]
async fn bounded_response_reads_accept_exact_limit() {
    let (origin, task) = fixture(
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata",
        Duration::ZERO,
    )
    .await;
    let response = local(&origin, 4)
        .send(HttpRequest::new(HttpMethod::Get, &origin))
        .await
        .unwrap();
    assert_eq!(response.body, b"data");
    task.await.unwrap();
}

#[tokio::test]
async fn oversized_declared_and_chunked_responses_are_rejected() {
    for response in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 999999999\r\n\r\n".as_slice(),
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n"
            .as_slice(),
    ] {
        let (origin, task) = fixture(response, Duration::ZERO).await;
        let error = local(&origin, 4)
            .send(HttpRequest::new(HttpMethod::Get, &origin))
            .await
            .unwrap_err();
        assert_eq!(error.kind, IntegrationErrorKind::Permanent);
        assert!(error.message.contains("byte limit"));
        task.await.unwrap();
    }
}

#[tokio::test]
async fn disconnected_writes_are_ambiguous_and_do_not_disclose_url_secrets() {
    let (origin, task) = fixture(b"", Duration::ZERO).await;
    let error = local(&origin, 20)
        .send(HttpRequest::new(
            HttpMethod::Post,
            format!("{origin}/?token=secret"),
        ))
        .await
        .unwrap_err();
    assert_eq!(error.kind, IntegrationErrorKind::AmbiguousSubmission);
    assert!(!error.to_string().contains("secret"));
    task.await.unwrap();
}

#[tokio::test]
async fn incomplete_or_oversized_write_responses_remain_ambiguous() {
    for response in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\na".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n".as_slice(),
        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nRetry-After: 12\r\n\r\n".as_slice(),
    ] {
        let (origin, task) = fixture(response, Duration::ZERO).await;
        let error = local(&origin, 10)
            .send(HttpRequest::new(HttpMethod::Post, &origin))
            .await
            .unwrap_err();
        assert_eq!(error.kind, IntegrationErrorKind::AmbiguousSubmission);
        if error.status == Some(503) {
            assert_eq!(error.retry_after_seconds, Some(12));
        }
        task.await.unwrap();
    }
}

#[tokio::test]
async fn deadlines_cover_response_waits_and_preserve_write_ambiguity() {
    let (origin, task) = fixture(
        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
        Duration::from_secs(2),
    )
    .await;
    let transport =
        ReqwestTransport::for_self_hosted(10, Duration::from_millis(50), &origin, true).unwrap();
    let error = transport
        .send(HttpRequest::new(HttpMethod::Post, &origin))
        .await
        .unwrap_err();
    assert_eq!(error.kind, IntegrationErrorKind::AmbiguousSubmission);
    task.abort();
}

#[tokio::test]
async fn redirects_are_returned_without_following_them() {
    let (origin, task) = fixture(
        b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\n\r\n",
        Duration::ZERO,
    )
    .await;
    assert_eq!(
        local(&origin, 10)
            .send(HttpRequest::new(HttpMethod::Get, &origin))
            .await
            .unwrap()
            .status,
        302
    );
    task.await.unwrap();
}

#[test]
fn invalid_limits_and_deadlines_fail_during_construction() {
    assert!(ReqwestTransport::new(0).is_err());
    assert!(ReqwestTransport::with_deadline(1, Duration::ZERO).is_err());
    assert!(ReqwestTransport::with_deadline(1, Duration::from_secs(121)).is_err());
}
