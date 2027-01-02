//! YouTube connection requests. The host binds one-time state, PKCE and
//! the exact registered callback to a single actor and application revision.
use crate::{Client, Code, Error, MAX_RESPONSE, Request, Transport, TransportError};
use reqwest::{Method, Url};
use serde::Deserialize;
use url::form_urlencoded;

pub const READ_SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";
pub const UPLOAD_SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
pub const WRITE_SCOPE: &str = "https://www.googleapis.com/auth/youtube";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Upload,
}

/// Client credentials and grants deliberately have no Debug or Serialize
/// implementation. Keep these values out of durable job messages.
pub struct Application<'a> {
    pub client_id: &'a str,
    pub client_secret: &'a str,
}

pub struct Grant {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Retain existing authority when a refresh omits the scopes. Never
    /// substitute requested scopes for missing evidence on an initial grant.
    pub granted_scopes: Option<Vec<String>>,
    pub expires_in: u64,
    pub refresh_token_expires_in: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: String,
    pub title: String,
}

fn present(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && value.bytes().all(|b| b.is_ascii_graphic())
}

fn callback(value: &str) -> Result<(), Error> {
    let u = Url::parse(value).map_err(|_| Code::InvalidInput)?;
    if !present(value, 2048)
        || u.fragment().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.host_str().is_none()
        || !(u.scheme() == "https"
            || (u.scheme() == "http"
                && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
    {
        return Err(Code::InvalidInput.into());
    }
    Ok(())
}

impl Application<'_> {
    fn validate(&self) -> Result<(), Error> {
        if !present(self.client_id, 300) || !present(self.client_secret, 1000) {
            return Err(Code::InvalidInput.into());
        }
        Ok(())
    }

    /// Use only the exact callback from a trusted registration. Never log
    /// the returned URL because it contains the one-time state.
    pub fn authorization_url(
        &self,
        redirect_uri: &str,
        access: Access,
        state: &str,
        challenge: &str,
    ) -> Result<Url, Error> {
        self.validate()?;
        callback(redirect_uri)?;
        if !present(state, 2048)
            || challenge.len() != 43
            || !challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(Code::InvalidInput.into());
        }
        let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
            .map_err(|_| Code::InvalidInput)?;
        let scopes = match access {
            Access::Read => READ_SCOPE.into(),
            Access::Upload => format!("{READ_SCOPE} {UPLOAD_SCOPE}"),
        };
        url.query_pairs_mut().extend_pairs([
            ("client_id", self.client_id),
            ("redirect_uri", redirect_uri),
            ("response_type", "code"),
            ("scope", scopes.as_str()),
            ("access_type", "offline"),
            ("include_granted_scopes", "true"),
            ("prompt", "consent"),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
        ]);
        Ok(url)
    }

    fn form(&self, fields: &[(&str, &str)]) -> Result<Request, Error> {
        self.validate()?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", self.client_id)
            .append_pair("client_secret", self.client_secret)
            .extend_pairs(fields)
            .finish();
        Request::token(body)
    }
}

#[derive(Deserialize)]
struct Tokens {
    token_type: String,
    access_token: String,
    refresh_token: Option<String>,
    scope: Option<String>,
    expires_in: u64,
    refresh_token_expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct Channels {
    items: Vec<Item>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}
#[derive(Deserialize)]
struct Item {
    id: String,
    snippet: Option<Snippet>,
}
#[derive(Deserialize)]
struct Snippet {
    title: Option<String>,
}

impl<T: Transport> Client<T> {
    async fn response<R: for<'de> Deserialize<'de>>(&self, req: Request) -> Result<R, Error> {
        let reply = self.0.send(req).await.map_err(|e| match e {
            TransportError::Unavailable => Code::Transient,
            TransportError::InvalidResponse => Code::InvalidResponse,
        })?;
        let status = reply.status;
        if status != 200 {
            let code = match status {
                400 | 401 => Code::Authentication,
                429 => Code::RateLimit,
                500..=599 => Code::Transient,
                _ => Code::Rejected,
            };
            let retry_after_seconds = reply
                .headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
                .filter(|v| *v > 0);
            return Err(Error {
                code,
                status: Some(status),
                retry_after_seconds,
            });
        }
        if reply.body.len() > MAX_RESPONSE {
            return Err(Code::InvalidResponse.into());
        }
        serde_json::from_slice(&reply.body).map_err(|_| Code::InvalidResponse.into())
    }

    async fn grant(&self, req: Request) -> Result<Grant, Error> {
        let token: Tokens = self.response(req).await?;
        if !token.token_type.eq_ignore_ascii_case("Bearer")
            || !present(&token.access_token, 16384)
            || token
                .refresh_token
                .as_ref()
                .is_some_and(|t| !present(t, 16384))
            || !(1..=86400).contains(&token.expires_in)
            || token.refresh_token_expires_in == Some(0)
        {
            return Err(Code::InvalidResponse.into());
        }
        let granted_scopes = token.scope.map(|s| {
            s.split_ascii_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
        if granted_scopes
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.len() > 256 || !v.iter().all(|s| present(s, 1024)))
        {
            return Err(Code::InvalidResponse.into());
        }
        Ok(Grant {
            access_token: token.access_token,
            refresh_token: token.refresh_token,
            granted_scopes,
            expires_in: token.expires_in,
            refresh_token_expires_in: token.refresh_token_expires_in,
        })
    }

    /// Consume the attempt in durable storage before calling. Do not replay
    /// the exchange if delivery cannot be confirmed.
    pub async fn exchange_code(
        &self,
        app: &Application<'_>,
        redirect_uri: &str,
        code: &str,
        verifier: &str,
    ) -> Result<Grant, Error> {
        callback(redirect_uri)?;
        if !present(code, 8192)
            || !(43..=128).contains(&verifier.len())
            || !verifier
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        {
            return Err(Code::InvalidInput.into());
        }
        self.grant(app.form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
        ])?)
        .await
    }

    /// The host serializes refresh with a lease and a conditional token revision.
    pub async fn refresh(
        &self,
        app: &Application<'_>,
        refresh_token: &str,
    ) -> Result<Grant, Error> {
        if !present(refresh_token, 16384) {
            return Err(Code::InvalidInput.into());
        }
        self.grant(app.form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ])?)
        .await
    }

    /// A grant must resolve to one unambiguous channel before a write.
    pub async fn channel(&self, token: &str) -> Result<Channel, Error> {
        let url=Url::parse("https://www.googleapis.com/youtube/v3/channels?part=id%2Csnippet&mine=true&maxResults=2").map_err(|_|Code::InvalidInput)?;
        let page: Channels = self
            .response(Request::new(token, Method::GET, url)?)
            .await?;
        let [item] = page.items.as_slice() else {
            return Err(Code::InvalidResponse.into());
        };
        if page.next_page_token.is_some()
            || !(1..=128).contains(&item.id.len())
            || !item
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(Code::InvalidResponse.into());
        }
        let title = item
            .snippet
            .as_ref()
            .and_then(|s| s.title.as_ref())
            .filter(|v| !v.trim().is_empty() && v.len() <= 1024)
            .unwrap_or(&item.id);
        Ok(Channel {
            id: item.id.clone(),
            title: title.clone(),
        })
    }
}
