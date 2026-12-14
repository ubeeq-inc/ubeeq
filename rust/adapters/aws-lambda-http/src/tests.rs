use super::*;
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::{Duration, timeout},
};

async fn fixture(event: LambdaEvent<Value>) -> Result<HttpResponse, Error> {
    let payload = event.payload;
    assert_eq!(
        event.context.request_id,
        format!("req-{}", payload.as_str().unwrap())
    );
    if payload == "buffer" {
        return Ok(FunctionResponse::BufferedResponse(
            json!({"statusCode":503,"body":"unavailable"}),
        ));
    }
    if payload == "failed" {
        return Err("private failure".into());
    }
    if payload == "panic" {
        panic!("private failure");
    }
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tx.send(Ok(Bytes::from_static(&[0, 255, 42])))
        .await
        .unwrap();
    if payload == "late" {
        tx.send(Err(std::io::Error::other("private failure")))
            .await
            .unwrap();
    }
    tx.send(Ok(Bytes::from_static(b"tail"))).await.unwrap();
    Ok(FunctionResponse::StreamingResponse(
        lambda_runtime::StreamResponse {
            metadata_prelude: serde_json::from_value(
                json!({"statusCode":206,"headers":{"content-type":"video/mp4","content-range":"bytes 0-6/10"},"cookies":[]}),
            )?,
            stream: BodyStream::new(rx),
        },
    ))
}

async fn line(reader: &mut BufReader<TcpStream>) -> String {
    let mut text = String::new();
    assert!(reader.read_line(&mut text).await.unwrap() > 0);
    text.strip_suffix("\r\n").unwrap().to_owned()
}

async fn headers(reader: &mut BufReader<TcpStream>) -> HeaderMap {
    let mut fields = HeaderMap::new();
    loop {
        let field = line(reader).await;
        if field.is_empty() {
            return fields;
        }
        let (key, value) = field.split_once(':').unwrap();
        fields.append(
            key.parse::<http::HeaderName>().unwrap(),
            value.trim().parse().unwrap(),
        );
    }
}

async fn exchange(server: &TcpListener, mode: &str) {
    let mut next = BufReader::new(server.accept().await.unwrap().0);
    assert_eq!(
        line(&mut next).await,
        "GET /2018-06-01/runtime/invocation/next HTTP/1.1"
    );
    headers(&mut next).await;
    let payload = serde_json::to_string(mode).unwrap();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nLambda-Runtime-Aws-Request-Id: req-{mode}\r\nLambda-Runtime-Invocation-Id: id-{mode}\r\nLambda-Runtime-Deadline-Ms: 4102444800000\r\n\r\n{payload}",
        payload.len()
    );
    next.write_all(reply.as_bytes()).await.unwrap();
    drop(next);
    let mut post = BufReader::new(server.accept().await.unwrap().0);
    let route = if matches!(mode, "panic" | "failed") {
        "error"
    } else {
        "response"
    };
    assert_eq!(
        line(&mut post).await,
        format!("POST /2018-06-01/runtime/invocation/req-{mode}/{route} HTTP/1.1")
    );
    let fields = headers(&mut post).await;
    assert_eq!(fields[INVOCATION], format!("id-{mode}"));
    if matches!(mode, "buffer" | "panic" | "failed") {
        assert!(!fields.contains_key("lambda-runtime-function-response-mode"));
        let mut raw = vec![0; fields["content-length"].to_str().unwrap().parse().unwrap()];
        post.read_exact(&mut raw).await.unwrap();
        let body: Value = serde_json::from_slice(&raw).unwrap();
        if mode == "buffer" {
            assert_eq!(body, json!({"statusCode":503,"body":"unavailable"}));
        } else {
            assert!(!body.to_string().contains("private failure"));
            assert!(body["errorMessage"].is_string());
        }
    } else {
        assert_eq!(fields["lambda-runtime-function-response-mode"], "streaming");
        assert_eq!(fields["transfer-encoding"], "chunked");
        assert_eq!(
            fields["content-type"],
            "application/vnd.awslambda.http-integration-response"
        );
        for name in [ERROR_TYPE, ERROR_BODY] {
            assert!(fields["trailer"].to_str().unwrap().contains(name));
        }
        let mut bytes = vec![];
        loop {
            let n = usize::from_str_radix(&line(&mut post).await, 16).unwrap();
            if n == 0 {
                break;
            }
            let offset = bytes.len();
            bytes.resize(offset + n, 0);
            post.read_exact(&mut bytes[offset..]).await.unwrap();
            assert_eq!(line(&mut post).await, "");
        }
        let trailers = headers(&mut post).await;
        let split = bytes.windows(8).position(|s| s == [0; 8]).unwrap();
        let meta: Value = serde_json::from_slice(&bytes[..split]).unwrap();
        assert_eq!(meta["statusCode"], 206);
        assert_eq!(meta["headers"]["content-range"], "bytes 0-6/10");
        if mode == "late" {
            assert_eq!(&bytes[split + 8..], &[0, 255, 42]);
            assert_eq!(trailers[ERROR_TYPE], "Runtime.StreamError");
            assert_eq!(
                STANDARD.decode(trailers[ERROR_BODY].as_bytes()).unwrap(),
                b"Response stream failed"
            );
        } else {
            assert_eq!(&bytes[split + 8..], b"\0\xff*tail");
            assert!(trailers.is_empty());
        }
    }
    post.write_all(b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
        .await
        .unwrap();
}

#[tokio::test]
async fn runtime_wire() {
    if std::env::var_os("HTTP_WIRE_CHILD").is_some() {
        let address: std::net::SocketAddr = std::env::var("AWS_LAMBDA_RUNTIME_API")
            .unwrap()
            .parse()
            .unwrap();
        assert!(address.ip().is_loopback());
        run(fixture).await.unwrap();
        return;
    }
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::runtime_wire", "--nocapture"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .env_clear()
        .env("HTTP_WIRE_CHILD", "1")
        .env(
            "AWS_LAMBDA_RUNTIME_API",
            server.local_addr().unwrap().to_string(),
        )
        .env("AWS_LAMBDA_FUNCTION_NAME", "fixture")
        .env("AWS_LAMBDA_FUNCTION_MEMORY_SIZE", "256")
        .env("AWS_LAMBDA_FUNCTION_VERSION", "1")
        .spawn()
        .unwrap();
    let result = AssertUnwindSafe(timeout(Duration::from_secs(15), async {
        for mode in ["ok", "late", "buffer", "failed", "panic", "ok"] {
            exchange(&server, mode).await;
        }
    }))
    .catch_unwind()
    .await;
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap().unwrap();
}
