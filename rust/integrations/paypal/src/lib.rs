//! Server-side PayPal operations. All requests use fixed origins,
//! bounded bodies and no redirects. Never include provider data in errors.
#![forbid(unsafe_code)]
pub mod capture;
pub mod webhook;
use reqwest::{Client, Response};
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Credentials,
    Identity,
    Rejected,
    Unknown,
}
type Result<T> = std::result::Result<T, Error>;
pub struct Subscription {
    client: Client,
    url: String,
    token: String,
    terminal: bool,
}
fn identifier(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
async fn json_body(mut response: Response) -> Result<Value> {
    if !response.status().is_success() {
        return Err(Error::Unknown);
    }
    let mut data = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unknown)? {
        if chunk.len() > 65536 - data.len() {
            return Err(Error::Unknown);
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| Error::Unknown)
}

fn api_origin(environment: &str) -> Result<&'static str> {
    match environment {
        "sandbox" => Ok("https://api-m.sandbox.paypal.com"),
        "live" => Ok("https://api-m.paypal.com"),
        _ => Err(Error::Credentials),
    }
}
async fn authenticate(origin: &str, client_id: &str, secret: &str) -> Result<(Client, String)> {
    if !identifier(client_id, 512) || secret.is_empty() || secret.encode_utf16().count() > 8192 {
        return Err(Error::Credentials);
    }
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| Error::Unknown)?;
    let response = client
        .post(format!("{origin}/v1/oauth2/token"))
        .basic_auth(client_id, Some(secret))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=client_credentials")
        .send()
        .await
        .map_err(|_| Error::Unknown)?;
    let auth = json_body(response).await?;
    if !auth["token_type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("bearer"))
        || !auth["expires_in"].as_f64().is_some_and(|n| n > 0.0)
    {
        return Err(Error::Credentials);
    }
    let token = auth["access_token"]
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or(Error::Credentials)?
        .to_owned();
    Ok((client, token))
}

impl Subscription {
    pub async fn observe(
        environment: &str,
        client_id: &str,
        secret: &str,
        id: &str,
        reference: &str,
        plan: &str,
    ) -> Result<Self> {
        let origin = api_origin(environment)?;
        Self::read(origin, client_id, secret, id, reference, plan).await
    }
    async fn read(
        origin: &str,
        client_id: &str,
        secret: &str,
        id: &str,
        reference: &str,
        plan: &str,
    ) -> Result<Self> {
        if !identifier(id, 200) || reference.is_empty() || plan.is_empty() {
            return Err(Error::Identity);
        }
        let (client, token) = authenticate(origin, client_id, secret).await?;
        let url = format!("{origin}/v1/billing/subscriptions/{id}");
        let remote = json_body(
            client
                .get(&url)
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|_| Error::Unknown)?,
        )
        .await?;
        if remote["id"] != id || remote["custom_id"] != reference || remote["plan_id"] != plan {
            return Err(Error::Identity);
        }
        let terminal = match remote["status"].as_str() {
            Some("CANCELLED" | "EXPIRED") => true,
            Some("ACTIVE" | "SUSPENDED" | "APPROVAL_PENDING" | "APPROVED") => false,
            _ => return Err(Error::Unknown),
        };
        Ok(Self {
            client,
            url,
            token,
            terminal,
        })
    }
    pub fn terminal(&self) -> bool {
        self.terminal
    }
    /// Consume this observation so retries always begin with a new status read.
    pub async fn cancel(self) -> Result<()> {
        if self.terminal {
            return Ok(());
        }
        let response = self
            .client
            .post(format!("{}/cancel", self.url))
            .bearer_auth(self.token)
            .json(&json!({"reason":"Cancelled by the subscriber"}))
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        match response.status().as_u16() {
            204 => Ok(()),
            400 | 401 | 403 | 404 | 422 => Err(Error::Rejected),
            _ => Err(Error::Unknown),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    async fn exercise(status: &str, plan: &str, reply: Option<u16>) -> Result<()> {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let remote = json!({"id":"I-1","custom_id":"ref","plan_id":plan,"status":status});
        let worker = thread::spawn(move || {
            for i in 0..if reply.is_some() { 3 } else { 2 } {
                let (mut stream, _) = server.accept().unwrap();
                let mut data = vec![];
                let mut buf = [0; 2048];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buf[..n]);
                    let msg = String::from_utf8_lossy(&data);
                    if msg.contains("\r\n\r\n")
                        && match i {
                            0 => msg.ends_with("grant_type=client_credentials"),
                            1 => true,
                            _ => msg.ends_with('}'),
                        }
                    {
                        break;
                    }
                }
                let text = String::from_utf8(data).unwrap();
                let (code, body) = match i {
                    0 => {
                        assert!(text.starts_with("POST /v1/oauth2/token "));
                        assert!(text.to_lowercase().contains("authorization: basic "));
                        (
                            200,
                            json!({"access_token":"test","token_type":"Bearer","expires_in":90})
                                .to_string(),
                        )
                    }
                    1 => {
                        assert!(text.starts_with("GET /v1/billing/subscriptions/I-1 "));
                        (200, remote.to_string())
                    }
                    _ => {
                        assert!(text.starts_with("POST /v1/billing/subscriptions/I-1/cancel "));
                        assert!(text.contains("Cancelled by the subscriber"));
                        (reply.unwrap(), String::new())
                    }
                };
                if i > 0 {
                    assert!(text.to_lowercase().contains("authorization: bearer test"));
                }
                write!(
                    stream,
                    "HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let result = match Subscription::read(&origin, "app", "secret", "I-1", "ref", "P-1").await {
            Ok(s) => s.cancel().await,
            Err(e) => Err(e),
        };
        worker.join().unwrap();
        result
    }
    #[tokio::test]
    async fn checks_identity_and_distinguishes_unknown_from_rejection() {
        assert_eq!(exercise("ACTIVE", "P-1", Some(204)).await, Ok(()));
        assert_eq!(
            exercise("ACTIVE", "P-1", Some(503)).await,
            Err(Error::Unknown)
        );
        assert_eq!(
            exercise("ACTIVE", "P-1", Some(422)).await,
            Err(Error::Rejected)
        );
        assert_eq!(
            exercise("ACTIVE", "other", None).await,
            Err(Error::Identity)
        );
        for state in ["CANCELLED", "EXPIRED"] {
            assert_eq!(exercise(state, "P-1", None).await, Ok(()));
        }
    }
}

pub mod registration;
