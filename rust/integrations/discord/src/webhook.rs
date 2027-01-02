//! Verify an incoming webhook and optionally read its channel. Verification
//! uses GET only. Neither the credential nor the request URL is printable.
use super::{Client, Duration, HeaderValue, StatusCode, Value, retry};

mod channel;
pub use channel::{Channel, ForumTag};
#[cfg(test)]
mod tests;

const API: &str = "https://discord.com/api/v10";
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidUrl,
    InvalidCredential,
    Unavailable,
    RateLimited { retry_after_seconds: u32 },
    InvalidResponse,
    WrongDestination,
}

pub(super) fn snowflake(s: &str) -> bool {
    (15..=22).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn label(s: &str, secret: &str) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= 100
        && !s.chars().any(char::is_control)
        && !s.contains(secret)
        && !s.to_ascii_lowercase().contains("/webhooks/")
}

/// A secret, restricted to the incoming webhook path. No Debug or Serialize.
pub struct Incoming {
    id: String,
    token: String,
}

impl Incoming {
    pub fn parse(input: &str) -> Result<Self, Error> {
        let raw = input.trim();
        // Match the original spelling. A URL parser could otherwise fold
        // dot segments, backslashes or control characters into a valid path.
        let rest = raw
            .strip_prefix("https://discord.com/api/webhooks/")
            .or_else(|| raw.strip_prefix("https://discord.com/api/v10/webhooks/"))
            .ok_or(Error::InvalidUrl)?;
        let (id, token) = rest.split_once('/').ok_or(Error::InvalidUrl)?;
        if !snowflake(id)
            || !(30..=200).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::InvalidUrl);
        }
        Ok(Self {
            id: id.into(),
            token: token.into(),
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    /// For encrypted credential storage only. Never include this in a response.
    pub fn secret_url(&self) -> String {
        self.endpoint(API)
    }
    fn endpoint(&self, base: &str) -> String {
        format!("{base}/webhooks/{}/{}", self.id, self.token)
    }

    fn identity(&self, body: &Value) -> Result<Identity, Error> {
        if body["type"].as_u64() != Some(1)
            || body["id"] != self.id
            || body.get("token").is_some_and(|s| s != &self.token)
        {
            return Err(Error::WrongDestination);
        }
        let channel_id = body["channel_id"]
            .as_str()
            .filter(|s| snowflake(s))
            .ok_or(Error::InvalidResponse)?;
        let guild_id = match &body["guild_id"] {
            Value::Null => None,
            Value::String(s) if snowflake(s) => Some(s.clone()),
            _ => return Err(Error::InvalidResponse),
        };
        let name = match &body["name"] {
            Value::Null => None,
            Value::String(s) if label(s, &self.token) => Some(s.clone()),
            _ => return Err(Error::InvalidResponse),
        };
        let avatar_url = body["avatar"].as_str().and_then(|hash| {
            let digest = hash.strip_prefix("a_").unwrap_or(hash);
            if digest.len() != 32
                || hash.contains(&self.token)
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return None;
            }
            let ext = if hash.starts_with("a_") { "gif" } else { "png" };
            Some(format!(
                "https://cdn.discordapp.com/avatars/{}/{hash}.{ext}?size=64",
                self.id
            ))
        });
        Ok(Identity {
            webhook_id: self.id.clone(),
            channel_id: channel_id.into(),
            guild_id,
            name,
            avatar_url,
        })
    }
}

/// A projection of the verified response. Extra provider fields are discarded.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub webhook_id: String,
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

pub struct Inspector {
    client: Client,
    base: String,
}

impl Inspector {
    pub fn new() -> Result<Self, Error> {
        let client = Self::client()?;
        Ok(Self {
            client,
            base: API.to_owned(),
        })
    }
    pub(super) fn client() -> Result<Client, Error> {
        Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Unavailable)
    }
    /// Read the incoming webhook using its own secret. No bot header is sent.
    pub async fn inspect(&self, webhook: &Incoming) -> Result<Identity, Error> {
        let body = Self::read(self.client.get(webhook.endpoint(&self.base))).await?;
        webhook.identity(&body)
    }

    async fn read(request: reqwest::RequestBuilder) -> Result<Value, Error> {
        Self::read_bounded(request, MAX_BYTES).await
    }

    pub(super) async fn read_bounded(
        request: reqwest::RequestBuilder,
        max_bytes: usize,
    ) -> Result<Value, Error> {
        let response = request.send().await.map_err(|_| Error::Unavailable)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(Error::InvalidCredential);
            }
            StatusCode::TOO_MANY_REQUESTS => {
                let seconds = response
                    .headers()
                    .get("retry-after")
                    .and_then(|s| s.to_str().ok())
                    .map(retry)
                    .unwrap_or_default();
                return Err(Error::RateLimited {
                    retry_after_seconds: seconds,
                });
            }
            _ => return Err(Error::Unavailable),
        }
        Self::response_json(response, max_bytes).await
    }
    pub(super) async fn response_json(
        mut response: reqwest::Response,
        max_bytes: usize,
    ) -> Result<Value, Error> {
        if response
            .content_length()
            .is_some_and(|n| n > max_bytes as u64)
        {
            return Err(Error::InvalidResponse);
        }
        let mut bytes = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if part.len() > max_bytes - bytes.len() {
                return Err(Error::InvalidResponse);
            }
            bytes.extend_from_slice(&part);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
    }
}
