use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};
const CALLBACK: &str = "https://shop.example.test/api/webhooks/paypal/one";
fn server(steps: Vec<(&'static str, u16, Value)>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let auth = (
            "POST /v1/oauth2/token",
            200,
            json!({"access_token":"fixture","expires_in":90,"token_type":"Bearer"}),
        );
        for (path, status, data) in std::iter::once(auth).chain(steps) {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut raw = vec![];
            while !raw.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                raw.push(byte[0]);
            }
            let headers = String::from_utf8(raw).unwrap();
            assert!(headers.starts_with(&format!("{path} HTTP/1.1")));
            let size = headers
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .map(|v| v.parse().unwrap())
                .unwrap_or(0);
            let mut body = vec![0; size];
            stream.read_exact(&mut body).unwrap();
            if path.ends_with("token") {
                assert!(headers.contains("authorization: Basic "));
                assert_eq!(body, b"grant_type=client_credentials");
            } else {
                assert!(headers.contains("authorization: Bearer fixture"));
                if !body.is_empty() {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    let events = if path.starts_with("PATCH") {
                        assert_eq!(payload[0]["path"], "/event_types");
                        &payload[0]["value"]
                    } else {
                        assert_eq!(payload["url"], CALLBACK);
                        &payload["event_types"]
                    };
                    assert_eq!(events.as_array().unwrap().len(), 22);
                }
            }
            if status == 0 {
                continue;
            }
            let body = if status == 204 {
                String::new()
            } else {
                data.to_string()
            };
            write!(stream,"HTTP/1.1 {status} fixture\r\nContent-length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (origin, handle)
}
const LIST: &str = "GET /v1/notifications/webhooks";
#[tokio::test]
async fn recover_lost_create_response_and_delete_only_exact_match() {
    let other = json!({"id":"other","url":format!("{CALLBACK}2"),"event_types":[]});
    let owned = json!({"id":"ours","url":CALLBACK,"event_types":[]});
    let list = json!({"webhooks":[other,owned]});
    let complete = json!({"id":"ours","url":CALLBACK,"event_types":EVENTS.iter().map(|name|json!({"name":name})).collect::<Vec<_>>()});
    let (base, server) = server(vec![
        (LIST, 200, json!({"webhooks":[other]})),
        ("POST /v1/notifications/webhooks", 0, Value::Null),
        (LIST, 200, list.clone()),
        ("PATCH /v1/notifications/webhooks/ours", 200, complete),
        (LIST, 200, list),
        ("DELETE /v1/notifications/webhooks/ours", 204, Value::Null),
    ]);
    let app = Registration::open(&base, "app", "secret").await.unwrap();
    assert_eq!(app.ensure(CALLBACK, async || true).await, Err(UNKNOWN));
    assert_eq!(
        app.ensure(CALLBACK, async || true).await.unwrap().id,
        "ours"
    );
    app.remove(CALLBACK, async || true).await.unwrap();
    server.join().unwrap();
}
#[tokio::test]
async fn refuse_duplicates_lost_lock_and_provider_rejections() {
    let hook = json!({"id":"ours","url":CALLBACK,"event_types":[]});
    let (base, server) = server(vec![
        (LIST, 200, json!({"webhooks":[hook,hook]})),
        (LIST, 200, json!({"webhooks":[]})),
        (LIST, 200, json!({"webhooks":[hook]})),
        (
            LIST,
            400,
            json!({"details":[{"issue":"WEBHOOK_NUMBER_LIMIT_EXCEEDED"}]}),
        ),
        (LIST, 429, json!({"message":"secret"})),
        (
            LIST,
            200,
            json!({"webhooks":[{"id":"../path","url":CALLBACK,"event_types":[]}]}),
        ),
    ]);
    let app = Registration::open(&base, "app", "secret").await.unwrap();
    assert_eq!(
        app.ensure(CALLBACK, async || true).await,
        Err("duplicate_managed_webhooks")
    );
    assert_eq!(
        app.ensure(CALLBACK, async || false).await,
        Err("connection_busy")
    );
    assert_eq!(
        app.remove(CALLBACK, async || false).await,
        Err("connection_busy")
    );
    for code in [
        "webhook_limit_reached",
        "rate_limited",
        "invalid_provider_id",
    ] {
        assert_eq!(app.ensure(CALLBACK, async || true).await, Err(code));
    }
    server.join().unwrap();
}
