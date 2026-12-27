//! Bounded HTTPS reads of an authorized public image.
//! Host code must authorize the source, recheck it before use, decode the
//! returned bytes with limits and decide whether disclosure is permitted.

use reqwest::{
    Client, Response, StatusCode, Url,
    dns::{Addrs, Name, Resolve, Resolving},
    header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::lookup_host, time::timeout};

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const ACCEPTED: [&str; 4] = ["image/jpeg", "image/png", "image/webp", "image/gif"];
const PORT: u16 = 443;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSource,
    LookupTimeout,
    Address,
    Timeout,
    Unavailable,
    TooLarge,
    Empty,
    Mismatch,
}

/// The media bytes may contain private metadata. Avoid logging them.
pub struct Image {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("mime", &self.mime)
            .field("size", &self.bytes.len())
            .finish()
    }
}

fn parse(raw: &str) -> Result<Url, Error> {
    if raw.encode_utf16().take(2001).count() > 2000
        || raw.chars().any(char::is_control)
        || raw.contains('\\')
    {
        return Err(Error::InvalidSource);
    }
    let authority = raw
        .split_once("://")
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
        .and_then(|(_, tail)| tail.split(['/', '?', '#']).next())
        .ok_or(Error::InvalidSource)?;
    if authority.is_empty() || authority.contains('@') || raw.trim() != raw {
        return Err(Error::InvalidSource);
    }
    let mut url = Url::parse(raw).map_err(|_| Error::InvalidSource)?;
    let name = url.domain().ok_or(Error::InvalidSource)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || name.len() > 253
        || !name.contains('.')
        || name.ends_with(".local")
        || name.ends_with(".localhost")
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(Error::InvalidSource);
    }
    url.set_fragment(None);
    Ok(url)
}

/// Conservative egress policy. Reject the entire answer set if even one
/// entry is disallowed. IPv4-mapped IPv6 is outside the allowed block.
fn allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !matches!(
            v.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(v) => {
            matches!(v.segments()[0], 0x2000..=0x3ffe)
                && !matches!(v.segments()[0], 0x2001 | 0x2002)
        }
    }
}

struct Pinned {
    name: String,
    address: SocketAddr,
}

impl Pinned {
    fn new(host: &str, mut answers: impl Iterator<Item = SocketAddr>) -> Result<Self, Error> {
        let usable = |a: SocketAddr| a.port() == PORT && allowed(a.ip());
        let address = answers
            .next()
            .filter(|a| usable(*a))
            .ok_or(Error::Address)?;
        if !answers.all(usable) {
            return Err(Error::Address);
        }
        Ok(Self {
            name: host.to_owned(),
            address,
        })
    }
}

// Replacement resolver, not a host override with a fallback. TLS still
// authenticates the original hostname. No second system lookup is possible.
impl Resolve for Pinned {
    fn resolve(&self, name: Name) -> Resolving {
        let result = if name.as_str() == self.name {
            Ok(Box::new(std::iter::once(self.address)) as Addrs)
        } else {
            Err("Unexpected image origin".into())
        };
        Box::pin(std::future::ready(result))
    }
}

fn failure(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        Error::Timeout
    } else {
        Error::Unavailable
    }
}

fn signature(mime: &str, data: &[u8]) -> bool {
    match mime {
        "image/jpeg" => data.starts_with(&[255, 216, 255]),
        "image/png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/webp" => data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"),
        "image/gif" => data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a"),
        _ => false,
    }
}

async fn collect(mut response: Response, maximum: usize) -> Result<Image, Error> {
    let headers = response.headers();
    if response.status() != StatusCode::OK
        || headers.get_all(CONTENT_TYPE).iter().count() != 1
        || headers.get_all(CONTENT_LENGTH).iter().count() > 1
        || headers
            .get_all(CONTENT_ENCODING)
            .iter()
            .any(|h| !h.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(Error::Unavailable);
    }
    let mime = headers
        .get(CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.split(';').next())
        .and_then(|s| {
            ACCEPTED
                .into_iter()
                .find(|kind| kind.eq_ignore_ascii_case(s.trim()))
        })
        .ok_or(Error::Unavailable)?;
    let length = headers
        .get(CONTENT_LENGTH)
        .map(|v| {
            v.to_str()
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(Error::Unavailable)
        })
        .transpose()?;
    if length.is_some_and(|len| len > maximum) {
        return Err(Error::Unavailable);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        if chunk.len() > maximum - bytes.len() {
            return Err(Error::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err(Error::Empty);
    }
    if length.is_some_and(|len| len != bytes.len()) {
        return Err(Error::Unavailable);
    }
    if !signature(mime, &bytes) {
        return Err(Error::Mismatch);
    }
    Ok(Image { mime, bytes })
}

async fn request(url: Url, pin: Pinned, maximum: usize) -> Result<Image, Error> {
    let address = pin.address;
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .dns_resolver(Arc::new(pin))
        .read_timeout(Duration::from_secs(15))
        .timeout(TIMEOUT)
        .build()
        .map_err(failure)?;
    let response = client
        .get(url)
        .header(ACCEPT, ACCEPTED.join(","))
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(failure)?;
    if response.remote_addr() != Some(address) {
        return Err(Error::Address);
    }
    collect(response, maximum).await
}

/// Fetch one previously authorized public image without forwarding user
/// credentials. The smaller of the supplied limit and 10 MiB applies.
/// Only PNG, JPEG, GIF and WebP are accepted. A signature check is not a decoder.
pub async fn fetch(source: &str, maximum: usize) -> Result<Image, Error> {
    if maximum == 0 {
        return Err(Error::TooLarge);
    }
    let url = parse(source)?;
    let name = url.domain().ok_or(Error::InvalidSource)?;
    let addresses = timeout(Duration::from_secs(5), lookup_host((name, PORT)))
        .await
        .map_err(|_| Error::LookupTimeout)?
        .map_err(|_| Error::Address)?;
    let pin = Pinned::new(name, addresses)?;
    timeout(TIMEOUT, request(url, pin, maximum.min(MAX_BYTES)))
        .await
        .map_err(|_| Error::Timeout)?
}

#[cfg(test)]
mod tests;
