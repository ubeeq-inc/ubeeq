//! Provider-neutral scoped byte transfer for a server-owned upload capability.
//! The caller persists the capability before transfer and reconciles every
//! uncertain outcome. A failed request is never proof of physical absence.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, future::Future};
pub mod original_stream;
pub mod upload_stream;
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
pub struct Scope<'a> {
    pub cell_id: &'a str,
    pub creator_id: &'a str,
}
/// Prefix comparison only. Derive scope from current trusted ownership, never
/// from the submitted key. No URL decoding is performed.
pub fn is_object_key_within_prefix(key: &str, prefix: &str) -> bool {
    let canonical = |s: &str| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c == '\\' || c == '%' || c <= '\u{001f}' || c == '\u{007f}')
            && s.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
    };
    let root = prefix.strip_suffix('/').unwrap_or(prefix);
    canonical(key) && canonical(root) && key.starts_with(&format!("{root}/"))
}
pub trait Accept: Sync {
    fn accept(
        &self,
        id: &str,
        scope: &Scope<'_>,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<()>> + Send;
}
pub trait Https: Sync {
    fn put(
        &self,
        url: &str,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<()>> + Send;
}
fn verify<'a>(upload: &'a Value, scope: &Scope<'_>, body: &[u8]) -> Result<&'a str> {
    let object = &upload["object"];
    let id = upload["uploadId"].as_str().filter(|s| !s.is_empty());
    let sum: String = Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if scope.cell_id.is_empty()
        || scope.creator_id.is_empty()
        || id.is_none()
        || !object["key"].as_str().is_some_and(|key| {
            is_object_key_within_prefix(
                key,
                &format!("cells/{}/creators/{}/", scope.cell_id, scope.creator_id),
            )
        })
        || object["byteLength"].as_f64() != Some(body.len() as f64)
        || object["checksum"].as_str() != Some(sum.as_str())
    {
        return Err("Internal upload content conflicts with its owned capability.".into());
    }
    Ok(id.unwrap())
}
/// `before` is a synchronous lifetime restriction, not authorization evidence.
pub async fn write_accept<A: Accept>(
    adapter: &A,
    upload: &Value,
    scope: &Scope<'_>,
    body: Vec<u8>,
    before: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let id = verify(upload, scope, &body)?;
    before()?;
    adapter.accept(id, scope, body).await
}
/// Only one HTTPS part is supported. URL/headers must be the capability obtained
/// by the trusted host or recovered from its actual persisted journal.
pub async fn write_https<H: Https>(
    transport: &H,
    upload: &Value,
    scope: &Scope<'_>,
    body: Vec<u8>,
    before: impl FnOnce() -> Result<()>,
) -> Result<()> {
    verify(upload, scope, &body)?;
    let parts = upload["parts"]
        .as_array()
        .filter(|p| p.len() == 1)
        .ok_or("A bounded HTTPS output upload is required.")?;
    let part = &parts[0];
    let url = part["url"]
        .as_str()
        .ok_or("A bounded HTTPS output upload is required.")?;
    if part["partNumber"].as_f64() != Some(1.) || reqwest::Url::parse(url)?.scheme() != "https" {
        return Err("A bounded HTTPS output upload is required.".into());
    }
    let headers = part
        .get("headers")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    before()?;
    transport.put(url, headers, body).await
}
/// Real transport: redirects are errors; responses are dropped without body
/// collection, including non-success responses. Physical recovery stays with
/// the caller's durable journal, not this transport.
pub struct NativeHttps {
    client: reqwest::Client,
}
impl NativeHttps {
    pub fn new() -> Result<Self> {
        Self::with_additional_roots(&[])
    }
    pub fn with_additional_roots(pem: &[&[u8]]) -> Result<Self> {
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(60));
        for cert in pem {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(cert)?);
        }
        Ok(Self {
            client: builder.build()?,
        })
    }
}
impl Https for NativeHttps {
    async fn put(&self, url: &str, headers: HashMap<String, String>, body: Vec<u8>) -> Result<()> {
        let mut request = self.client.put(url);
        for (k, v) in headers {
            request = request.header(k, v);
        }
        let response = request.body(body).send().await?;
        let ok = response.status().is_success();
        drop(response);
        if !ok {
            return Err("Output upload requires recovery.".into());
        }
        Ok(())
    }
}
