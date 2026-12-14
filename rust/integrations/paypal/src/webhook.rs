//! Verify incoming events against the stored webhook at a fixed provider origin.
//! The certificate URL is data only. Never dereference it.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Body,
    Headers,
    Certificate,
    Signature,
    Provider(Error),
}
impl Failure {
    pub fn response(&self) -> (u16, &'static str) {
        match self {
            Self::Body => (400, "invalid_webhook_body"),
            Self::Headers => (400, "invalid_webhook_headers"),
            Self::Certificate => (400, "invalid_certificate_url"),
            Self::Signature => (400, "invalid_webhook_signature"),
            Self::Provider(Error::Credentials) => (503, "invalid_credentials"),
            Self::Provider(_) => (503, "provider_outcome_unknown"),
        }
    }
}

pub struct Verified<'a> {
    raw: &'a str,
}
impl Verified<'_> {
    pub fn payload(&self) -> &str {
        self.raw
    }
}
type Check<T> = std::result::Result<T, Failure>;

fn prepare<'a, 'h>(
    webhook: &str,
    header: impl Fn(&str) -> Option<&'h str>,
    body: &'a [u8],
) -> Check<(&'a str, String)> {
    if !identifier(webhook, 200) {
        return Err(Failure::Provider(Error::Identity));
    }
    if body.len() > 1024 * 1024 {
        return Err(Failure::Body);
    }
    let raw = std::str::from_utf8(body).map_err(|_| Failure::Body)?;
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let event: Value = serde_json::from_str(text).map_err(|_| Failure::Body)?;
    if !event["id"].as_str().is_some_and(|v| identifier(v, 200))
        || !event["event_type"]
            .as_str()
            .is_some_and(|v| v.encode_utf16().count() <= 200)
    {
        return Err(Failure::Body);
    }
    let required = |name: &str| {
        header(name)
            .filter(|v| {
                !v.is_empty() && v.encode_utf16().count() <= 8192 && !v.contains(['\r', '\n'])
            })
            .ok_or(Failure::Headers)
    };
    let cert = required("paypal-cert-url")?;
    let path = cert
        .strip_prefix("https://api.paypal.com")
        .or_else(|| cert.strip_prefix("https://api.sandbox.paypal.com"))
        .ok_or(Failure::Certificate)?;
    let name = path
        .strip_prefix(":443")
        .unwrap_or(path)
        .strip_prefix("/v1/notifications/certs/")
        .ok_or(Failure::Certificate)?;
    if !identifier(name, 8192) {
        return Err(Failure::Certificate);
    }
    let mut request = json!({
        "auth_algo":required("paypal-auth-algo")?,"cert_url":cert,
        "transmission_id":required("paypal-transmission-id")?,
        "transmission_sig":required("paypal-transmission-sig")?,
        "transmission_time":required("paypal-transmission-time")?,"webhook_id":webhook
    })
    .to_string();
    // Embed exactly one validated JSON document without reordering its keys.
    request.pop();
    request.push_str(",\"webhook_event\":");
    request.push_str(text);
    request.push('}');
    Ok((raw, request))
}

pub async fn verify<'a, 'h>(
    environment: &str,
    client_id: &str,
    secret: &str,
    webhook: &str,
    header: impl Fn(&str) -> Option<&'h str>,
    body: &'a [u8],
) -> Check<Verified<'a>> {
    let origin = api_origin(environment).map_err(Failure::Provider)?;
    let (raw, request) = prepare(webhook, header, body)?;
    send(origin, client_id, secret, request).await?;
    Ok(Verified { raw })
}
async fn send(origin: &str, client_id: &str, secret: &str, request: String) -> Check<()> {
    let (client, token) = authenticate(origin, client_id, secret)
        .await
        .map_err(Failure::Provider)?;
    let response = client
        .post(format!(
            "{origin}/v1/notifications/verify-webhook-signature"
        ))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(request)
        .send()
        .await
        .map_err(|_| Failure::Provider(Error::Unknown))?;
    let reply = json_body(response).await.map_err(Failure::Provider)?;
    if reply["verification_status"] != "SUCCESS" {
        return Err(Failure::Signature);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const BODY: &str =
        r#"{ "id":"EV-1","event_type":"PAYMENT.CAPTURE.COMPLETED","resource":{"z":1,"a":2}}"#;
    const CERT: &str = "https://api.sandbox.paypal.com/v1/notifications/certs/CERT-123";
    fn headers(name: &str) -> Option<&'static str> {
        Some(if name == "paypal-cert-url" {
            CERT
        } else {
            "value"
        })
    }
    #[test]
    fn rejects_untrusted_input_before_authentication() {
        for cert in [
            format!("{CERT}?x"),
            format!("{CERT}#x"),
            CERT.replace("https:", "http:"),
            CERT.replace("paypal.com", "paypal.com.example"),
            CERT.replace("api.", "user@api."),
            format!("{CERT}/.."),
        ] {
            assert_eq!(
                prepare("WH", |_| Some(&cert), BODY.as_bytes()),
                Err(Failure::Certificate)
            );
        }
        for body in [
            b"{}".as_slice(),
            b"\xff",
            br#"{"id":"a/b","event_type":"x"}"#,
            br#"{"id":"a","event_type":1}"#,
            &vec![32; 1048577],
        ] {
            assert_eq!(prepare("WH", headers, body), Err(Failure::Body));
        }
        for value in [None, Some(""), Some("x\ry"), Some("x\ny")] {
            assert_eq!(
                prepare(
                    "WH",
                    |k| if k == "paypal-auth-algo" {
                        value
                    } else {
                        headers(k)
                    },
                    BODY.as_bytes()
                ),
                Err(Failure::Headers)
            );
        }
    }
    #[tokio::test]
    async fn only_explicit_success_accepts_an_event() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        for status in ["SUCCESS", "FAILURE", "success"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                for i in 0..2 {
                    let (mut conn, _) = listener.accept().unwrap();
                    let mut bytes = Vec::new();
                    let mut buf = [0; 2048];
                    loop {
                        let n = conn.read(&mut buf).unwrap();
                        assert!(n > 0);
                        bytes.extend_from_slice(&buf[..n]);
                        if bytes.ends_with(if i == 0 {
                            b"client_credentials".as_slice()
                        } else {
                            b"}}"
                        }) {
                            break;
                        }
                    }
                    let text = String::from_utf8(bytes).unwrap();
                    let response = if i == 0 {
                        assert!(text.starts_with("POST /v1/oauth2/token "));
                        json!({"access_token":"token","token_type":"Bearer","expires_in":60})
                    } else {
                        assert!(
                            text.starts_with("POST /v1/notifications/verify-webhook-signature ")
                        );
                        assert!(text.to_lowercase().contains("authorization: bearer token"));
                        assert!(text.contains(BODY));
                        let data: Value =
                            serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
                        assert_eq!(data["webhook_id"], "WH");
                        assert_eq!(data["cert_url"], CERT);
                        json!({"verification_status":status})
                    }
                    .to_string();
                    write!(conn,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",response.len()).unwrap();
                }
            });
            let (_, request) = prepare("WH", headers, BODY.as_bytes()).unwrap();
            let result = send(&origin, "app", "secret", request).await;
            server.join().unwrap();
            assert_eq!(
                result,
                if status == "SUCCESS" {
                    Ok(())
                } else {
                    Err(Failure::Signature)
                }
            );
        }
    }
}
