use super::*;
use crate::probe::AuthorizeAddress;
use reqwest::{Client, Method, header::HeaderValue};
use std::time::Duration;

/// Construct once per credential. The caller schedules shared account budgets.
pub struct Http<A> {
    token: String,
    addresses: A,
    client: Client,
}
fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
}
impl<A: AuthorizeAddress> Http<A> {
    pub fn new(addresses: A, token: String) -> Result<Self, Error> {
        if token.trim().is_empty() {
            return Err(Error::MissingAuthorization);
        }
        Ok(Self {
            addresses,
            token,
            client: builder().build().map_err(|_| Error::Rejected)?,
        })
    }
}
fn secret(value: &str) -> Result<HeaderValue, Error> {
    let mut header = HeaderValue::from_str(value).map_err(|_| Error::InvalidResponse)?;
    header.set_sensitive(true);
    Ok(header)
}
fn check(response: &reqwest::Response) -> Result<(), Error> {
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err(Error::MissingAuthorization),
        429 => Err(Error::RateLimited(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()?.parse().ok()),
        )),
        500.. => Err(Error::Unknown),
        _ => Err(Error::Rejected),
    }
}
impl<A: AuthorizeAddress> Transport for Http<A> {
    async fn api(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        if !path.starts_with("/api/hosting/v1/") {
            return Err(Error::InvalidTarget);
        }
        let url = format!("https://developers.hostinger.com{path}");
        let read = body.is_none();
        let req = match body {
            None => self.client.get(url),
            Some(v) => self
                .client
                .post(url)
                .header("Content-Type", "application/json")
                .body(v.to_string()),
        };
        let mut response = req
            .bearer_auth(&self.token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        if response.status() == 409 && (read || path.ends_with("/upload-urls")) {
            return Err(Error::Processing);
        }
        check(&response)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unknown)? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(Error::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        // Pace the sequential control requests before returning to the
        // worker. There must be no intentional delay between arm and POST.
        if !path.ends_with("/deploy") {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if bytes.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
    }
    async fn upload(&self, s: &Session, request: Tus<'_>) -> Result<Reply, Error> {
        let host = s.url.domain().ok_or(Error::InvalidTarget)?;
        let ip = self.addresses.authorize(&s.url).await?;
        let client = builder()
            .resolve(host, (ip, 443).into())
            .build()
            .map_err(|_| Error::Rejected)?;
        let req = match request {
            Tus::Head => client.head(s.url.clone()),
            Tus::Create(len) => client
                .post(s.url.clone())
                .header("Upload-Length", len)
                .header("Upload-Offset", "0"),
            Tus::Patch(offset, data) => client
                .request(Method::PATCH, s.url.clone())
                .header("Upload-Offset", offset)
                .header("Content-Type", "application/offset+octet-stream")
                .body(data.to_vec()),
        };
        let response = req
            .header("Tus-Resumable", "1.0.0")
            .header("X-Auth", secret(&s.auth)?)
            .header("X-Auth-Rest", secret(&s.rest_auth)?)
            .send()
            .await
            .map_err(|_| Error::Unknown)?;
        if response.status() != 404 {
            check(&response)?
        }
        let number = |name: &str| {
            response
                .headers()
                .get(name)?
                .to_str()
                .ok()?
                .parse::<usize>()
                .ok()
        };
        Ok(Reply {
            status: response.status().as_u16(),
            length: number("upload-length"),
            offset: number("upload-offset"),
        })
    }
}
