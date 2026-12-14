use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn checkout(currency: &str) -> Checkout<'_> {
    Checkout {
        environment: "sandbox",
        order_id: "O-1",
        merchant_id: "M-1",
        reference: "ref",
        currency,
        amount_minor: 1230,
        request_id: "persisted-id",
    }
}

#[test]
fn decimal_contract() {
    assert_eq!(
        minor(&json!("90071992547409.91"), "USD"),
        Ok(9007199254740991)
    );
    assert_eq!(minor(&json!("12.000"), "JPY"), Ok(12));
    for (value, currency) in [
        ("12.01", "JPY"),
        ("1.01", "XXX"),
        ("1e2", "USD"),
        ("+1", "USD"),
        ("1.", "USD"),
        ("1.001", "USD"),
        ("90071992547409.92", "USD"),
    ] {
        assert_eq!(minor(&json!(value), currency), Err(Error::Identity));
    }
}

fn fixtures() -> Vec<Value> {
    let process = std::process::Command::new("node")
        .arg("tests/capture.mjs")
        .output()
        .unwrap();
    assert!(
        process.status.success(),
        "{}",
        String::from_utf8_lossy(&process.stderr)
    );
    serde_json::from_slice(&process.stdout).unwrap()
}

const GET: &str = "GET /v2/checkout/orders/O-1 ";
const POST: &str = "POST /v2/checkout/orders/O-1/capture ";
const DETAIL: &str = "GET /v2/payments/captures/C-1 ";

// A zero status closes the socket without acknowledging the request.
pub(super) fn server(mut steps: Vec<(String, u16, Value)>) -> (String, thread::JoinHandle<()>) {
    steps.insert(
        0,
        (
            "POST /v1/oauth2/token ".into(),
            200,
            json!({"access_token":"fixture","expires_in":90,"token_type":"Bearer"}),
        ),
    );
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
    let task = thread::spawn(move || {
        for (path, status, body) in steps {
            let start = Instant::now();
            let mut stream = loop {
                if let Ok((socket, _)) = server.accept() {
                    break socket;
                }
                assert!(start.elapsed() < Duration::from_secs(5), "missing {path}");
                thread::sleep(Duration::from_millis(1));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut data = vec![];
            let mut buf = [0; 2048];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data);
                if let Some((headers, payload)) = text.split_once("\r\n\r\n") {
                    let length = headers
                        .lines()
                        .find_map(|h| {
                            h.to_ascii_lowercase()
                                .strip_prefix("content-length: ")?
                                .parse::<usize>()
                                .ok()
                        })
                        .unwrap_or_default();
                    if payload.len() >= length {
                        break;
                    }
                }
            }
            let text = String::from_utf8(data).unwrap();
            assert!(text.starts_with(&path), "expected {path}");
            let headers = text.to_ascii_lowercase();
            if !path.contains("oauth") {
                assert!(headers.contains("authorization: bearer fixture\r\n"));
            }
            if path == POST {
                assert!(headers.contains("paypal-request-id: persisted-id\r\n"));
                assert!(headers.contains("prefer: return=representation\r\n"));
            }
            if status == 0 {
                continue;
            }
            let body = if let Some(expected) = body.get("input") {
                let payload = text.split_once("\r\n\r\n").unwrap().1;
                let actual = if payload.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(payload).unwrap()
                };
                assert_eq!(&actual, expected);
                for (header, key) in [("paypal-request-id", "request"), ("prefer", "prefer")] {
                    let actual = text
                        .lines()
                        .filter_map(|line| line.split_once(": "))
                        .find(|(k, _)| k.eq_ignore_ascii_case(header))
                        .map(|(_, v)| v);
                    assert_eq!(actual, body[key].as_str());
                }
                &body["reply"]
            } else {
                &body
            };
            let data = body.to_string();
            write!(
                stream,
                "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",
                data.len()
            )
            .unwrap();
        }
    });
    (origin, task)
}

async fn run(currency: &str, steps: Vec<(&'static str, u16, Value)>) -> Result<Vec<Value>> {
    let (origin, task) = server(
        steps
            .into_iter()
            .map(|(k, n, v)| (k.into(), n, v))
            .collect(),
    );
    let result = match checkout(currency).read(&origin, "app", "fixture").await {
        Ok(Observation::Approved(session)) => session.capture().await,
        Ok(Observation::Evidence(rows)) => Ok(rows),
        Ok(Observation::NotApproved) => Ok(vec![]),
        Err(error) => Err(error),
    };
    task.join().unwrap();
    result
}

#[tokio::test]
async fn existing_captures_match_node_without_a_second_post() {
    for scenario in fixtures() {
        let mut steps = vec![(GET, 200, scenario["order"].clone())];
        for (index, detail) in scenario["captures"].as_array().unwrap().iter().enumerate() {
            steps.push((
                if index == 0 {
                    DETAIL
                } else {
                    "GET /v2/payments/captures/C-2 "
                },
                200,
                detail.clone(),
            ));
        }
        let result = run(scenario["currency"].as_str().unwrap(), steps)
            .await
            .unwrap();
        assert_eq!(json!(result), scenario["expected"]);
    }
}

#[tokio::test]
async fn post_outcomes_require_fresh_independent_evidence() {
    let case = &fixtures()[0];
    let mut approved = case["order"].clone();
    approved["status"] = json!("APPROVED");
    approved["purchase_units"][0]
        .as_object_mut()
        .unwrap()
        .remove("payments");
    for code in [201, 0, 503, 422] {
        let rows = run(
            "USD",
            vec![
                (GET, 200, approved.clone()),
                (POST, code, json!({"id":"not-evidence"})),
                (GET, 200, case["order"].clone()),
                (DETAIL, 200, case["captures"][0].clone()),
            ],
        )
        .await
        .unwrap();
        assert_eq!(json!(rows), case["expected"]);
    }
    for (code, error) in [
        (201, Error::Unknown),
        (0, Error::Unknown),
        (503, Error::Unknown),
        (422, Error::Rejected),
    ] {
        assert_eq!(
            run(
                "USD",
                vec![
                    (GET, 200, approved.clone()),
                    (POST, code, json!({})),
                    (GET, 200, approved.clone())
                ]
            )
            .await,
            Err(error)
        );
    }
    for field in [
        "/id",
        "/purchase_units/0/custom_id",
        "/purchase_units/0/payee/merchant_id",
        "/purchase_units/0/amount/currency_code",
        "/purchase_units/0/amount/value",
    ] {
        let mut invalid = approved.clone();
        *invalid.pointer_mut(field).unwrap() = json!("other");
        assert_eq!(
            run("USD", vec![(GET, 200, invalid)]).await,
            Err(Error::Identity)
        );
    }
    let mut detail = case["captures"][0].clone();
    detail["supplementary_data"]["related_ids"]["order_id"] = json!("other");
    assert_eq!(
        run(
            "USD",
            vec![(GET, 200, case["order"].clone()), (DETAIL, 200, detail)]
        )
        .await,
        Err(Error::Identity)
    );
    approved["status"] = json!("CREATED");
    assert!(
        run("USD", vec![(GET, 200, approved)])
            .await
            .unwrap()
            .is_empty()
    );
}
