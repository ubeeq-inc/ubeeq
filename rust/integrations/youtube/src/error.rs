use std::fmt;

/// A transport failure during the initial POST cannot be retried safely.
#[derive(Debug, Copy, Clone, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    Authentication,
    RateLimit,
    Transient,
    InvalidResponse,
    SessionExpired,
    AmbiguousInitiation,
    Rejected,
    InvalidInput,
}

/// A bounded, log-safe failure. No response body, credential or URL is retained.
#[derive(Debug, Copy, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Error {
    pub code: Code,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

impl From<Code> for Error {
    fn from(code: Code) -> Self {
        Self {
            code,
            status: None,
            retry_after_seconds: None,
        }
    }
}
impl Error {
    pub(crate) fn response(code: Code, status: u16) -> Self {
        Self {
            code,
            status: Some(status),
            retry_after_seconds: None,
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "YouTube upload {:?}", self.code)
    }
}
impl std::error::Error for Error {}
