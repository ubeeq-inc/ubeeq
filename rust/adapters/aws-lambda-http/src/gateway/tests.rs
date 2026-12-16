use super::*;

#[test]
fn route_aliases_cannot_disagree_between_routers() {
    for (event, expected, method) in [
        (
            json!({"path":"/rest","httpMethod":"POST","rawPath":"/other","requestContext":{"http":{"method":"PUT"}}}),
            "/rest",
            "POST",
        ),
        (
            json!({"version":"2.0","rawPath":"/http","path":"/unused","httpMethod":"PUT","requestContext":{"http":{"method":"PATCH"}}}),
            "/http",
            "PATCH",
        ),
        (
            json!({"version":"2.0","rawPath":"/http","requestPath":"/override","requestContext":{"http":{}}}),
            "/override",
            "GET",
        ),
        (
            json!({"rawPath":"/local","httpMethod":"DELETE"}),
            "/local",
            "DELETE",
        ),
    ] {
        let incoming = Incoming::parse(event.clone()).unwrap();
        assert_eq!(incoming.request.method().as_str(), method);
        assert_eq!(incoming.request.uri(), expected);
        assert_eq!(incoming.event, event);
        let aligned = route_event(event);
        for k in ["path", "rawPath"] {
            if let Some(path) = aligned.get(k) {
                assert_eq!(path, expected);
            }
        }
        assert!(aligned.get("httpMethod").is_none_or(|m| m == method));
        assert!(
            aligned["requestContext"]["http"]
                .get("method")
                .is_none_or(|m| m == method)
        );
        assert_eq!(route_event(aligned.clone()), aligned);
    }
}

#[test]
fn rest_parameters_keep_repetition_and_the_single_value_supplement() {
    let event = json!({"version":"1.0","path":"/read?x#1", "httpMethod":"POST",
      "queryStringParameters":{"a":"x + y","b":"!~*'()","z":"a/b"},
      "multiValueQueryStringParameters":{"a":["one","two","two"],"b":["!~*'()"]},
      "multiValueHeaders":{"X-First":["abc","def"],"X-Last":["first"]},
      "headers":{"x-last":"last","X-Request-ID":"provided"},
      "requestContext":{"identity":{"sourceIp":"192.0.2.22"},"requestId":"generated"},
      "body":"🦀"});
    let r = Incoming::parse(event).unwrap();
    assert_eq!(r.version, Version::Rest);
    assert_eq!(r.source_ip.as_deref(), Some("192.0.2.22"));
    assert_eq!(
        r.request.uri(),
        "/read%3Fx%231?a=one&a=two&a=two&a=x%20%2B%20y&b=!~*'()&z=a%2Fb"
    );
    assert_eq!(r.request.headers()["x-first"], "abc, def");
    assert_eq!(r.request.headers()["x-last"], "last");
    assert_eq!(r.request.headers()["x-request-id"], "provided");
    assert_eq!(r.request.headers()["content-length"], "4");
    assert_eq!(r.request.body(), "🦀".as_bytes());
}

#[test]
fn http_raw_parameters_and_binary_request_are_preserved() {
    let event = json!({"version":"2.0","rawPath":"/a%2Fb","rawQueryString":"a=x+y&a=x%20y&b=%2F",
        "requestContext":{"requestId":"generated","http":{"method":"PUT","sourceIp":"2001:db8::2"}},
        "headers":{"Authorization":"example"},"cookies":["a=1","b=2"],
        "body":"AP+A","isBase64Encoded":true});
    let aligned = route_event(event.clone());
    for key in [
        "headers",
        "rawQueryString",
        "cookies",
        "body",
        "isBase64Encoded",
    ] {
        assert_eq!(aligned[key], event[key]);
    }
    let r = Incoming::parse(event).unwrap();
    assert_eq!(r.version, Version::Http);
    assert_eq!(r.request.uri(), "/a%2Fb?a=x+y&a=x%20y&b=%2F");
    assert_eq!(r.source_ip.as_deref(), Some("2001:db8::2"));
    assert_eq!(r.request.body().as_ref(), [0, 255, 128]);
    assert_eq!(r.request.headers()["cookie"], "a=1; b=2");
    assert!(r.request.headers()["authorization"].is_sensitive());
    assert!(r.request.headers()["cookie"].is_sensitive());
    assert_eq!(r.request.headers()["x-request-id"], "generated");
}

#[test]
fn malformed_input_is_rejected_without_echoing_values() {
    for event in [
        Value::Null,
        json!({"version":"3.0"}),
        json!({"requestContext":{"elb":{}}}),
        json!({"version":"2.0","requestContext":{}}),
        json!({"headers":{"x":"private\r\nnext"}}),
        json!({"headers":{"authorization":"private"},"multiValueHeaders":{"Authorization":["other"]}}),
        json!({"multiValueHeaders":{"Authorization":["private","other"]}}),
        json!({"body":"private;","isBase64Encoded":true}),
        json!({"body":13}),
        json!({"path":123}),
        json!({"httpMethod":42}),
        json!({"body":"abc","headers":{"content-length":"1"}}),
        json!({"isBase64Encoded":"yes"}),
        json!({"multiValueQueryStringParameters":{"key":"private"}}),
        json!({"path":"https://example.invalid/private"}),
        json!({"httpMethod":"private method"}),
    ] {
        let err = Incoming::parse(event).err().expect("expected rejection");
        assert!(!err.to_string().contains("private"));
    }
}

#[test]
fn response_cookies_and_multi_value_headers_follow_payload_version() {
    for version in [Version::Rest, Version::Http] {
        let reply = Response::builder()
            .status(202)
            .header("X-List", "one")
            .header("x-list", "two")
            .header("Set-Cookie", "a=1")
            .header("set-cookie", "b=2")
            .body(Bytes::from_static(b"ok"))
            .unwrap();
        let out = version.respond(&Method::POST, reply, false).unwrap();
        assert_eq!(out["headers"], json!({"x-list":"one, two"}));
        assert_eq!(out["statusCode"], 202);
        assert_eq!(out["body"], "ok");
        assert_eq!(out["isBase64Encoded"], false);
        if version == Version::Http {
            assert_eq!(out["cookies"], json!(["a=1", "b=2"]));
            assert!(out.get("multiValueHeaders").is_none());
        } else {
            assert_eq!(
                out["multiValueHeaders"],
                json!({"x-list":["one","two"],"set-cookie":["a=1","b=2"]})
            );
            assert!(out.get("cookies").is_none());
        }
    }
}

#[test]
fn binary_bodies_survive_and_no_payload_statuses_stay_empty() {
    for (data, binary, encoding, expected) in [
        (vec![0, 255], false, "identity", "AP8="),
        (b"abc".to_vec(), true, "identity", "YWJj"),
        (b"abc".to_vec(), false, "gzip", "YWJj"),
    ] {
        let response = Response::builder()
            .header("content-encoding", encoding)
            .body(Bytes::from(data))
            .unwrap();
        let out = Version::Http
            .respond(&Method::GET, response, binary)
            .unwrap();
        assert_eq!(out["body"], expected);
        assert_eq!(out["isBase64Encoded"], true);
    }
    for (method, status) in [(Method::HEAD, 200), (Method::GET, 204), (Method::GET, 304)] {
        let response = Response::builder()
            .status(status)
            .body(Bytes::from_static(b"hidden"))
            .unwrap();
        assert_eq!(
            Version::Rest.respond(&method, response, false).unwrap()["body"],
            ""
        );
    }
}

#[tokio::test]
async fn one_shot_application_only_runs_after_validation() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let count = &calls;
    let service = |req: Incoming| async move {
        count.set(count.get() + 1);
        if req.request.method() == Method::POST {
            return Err(Error::InvalidBody);
        }
        Ok(Reply::Text(Response::new(Bytes::from_static(b"done"))))
    };
    let result = invoke(json!({"version":"2.0"}), service).await;
    assert_eq!(result, Err(Error::InvalidEvent));
    assert_eq!(calls.get(), 0);
    let result = invoke(json!({"httpMethod":"POST"}), service).await;
    assert_eq!(result, Err(Error::InvalidBody));
    assert_eq!(calls.get(), 1);
    let result = invoke(json!({"httpMethod":"GET"}), service).await.unwrap();
    assert_eq!(result["statusCode"], 200);
    assert_eq!(result["body"], "done");
    assert_eq!(calls.get(), 2);
}
