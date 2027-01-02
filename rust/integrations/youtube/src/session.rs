use crate::{Code, Error};
use reqwest::Url;
use std::fmt;

pub(crate) const PATH: &str = "/upload/youtube/v3/videos";

/// The entire URL is a bearer capability. Store only under encryption.
#[derive(Clone)]
pub struct Session(pub(crate) Url);

impl Session {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let invalid = || Error::from(Code::InvalidResponse);
        if value.len() > 16 * 1024
            || value
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        {
            return Err(invalid());
        }
        let url = Url::parse(value).map_err(|_| invalid())?;
        let path = value
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'));
        if url.scheme() != "https"
            || !matches!(
                url.host_str(),
                Some("www.googleapis.com" | "youtube.googleapis.com")
            )
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.path() != PATH
            || path.is_none_or(|(host, path)| {
                host.contains('@') || path.split('?').next() != Some(&PATH[1..])
            })
        {
            return Err(invalid());
        }
        let mut ids = url.query_pairs().filter(|(name, _)| name == "upload_id");
        if ids
            .next()
            .is_none_or(|(_, v)| v.trim().is_empty() || v.chars().any(char::is_control))
            || ids.next().is_some()
        {
            return Err(invalid());
        }
        Ok(Self(url))
    }

    /// Only for the host's protected credential store. Never log this value.
    pub fn expose_for_storage(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session([redacted])")
    }
}

pub(crate) fn video_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
