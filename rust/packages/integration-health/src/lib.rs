//! Project a saved integration's health for display. The host supplies
//! a credential-free description, safe issue text, the current clock and
//! its warning window. A projection does not grant access or verify a token.
use serde::{Deserialize, Serialize};
pub use ubeeq_ecmascript_date::{LocalTime, Utc};

/// Hosts may include a safe, user-facing diagnostic. Raw provider errors
/// and authentication material must stay outside this contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub code: String,
    pub message: String,
    pub remediation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<String>,
}

/// Maps the TypeScript IntegrationHealthConnection input. Unknown host
/// fields cannot flow into the returned token, sync or issue objects.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub connection_status: String,
    pub token_expires_at: Option<String>,
    pub granted_scopes: Option<Vec<String>>,
    pub rate_limited_until: Option<String>,
    pub last_successful_sync_at: Option<String>,
    pub last_sync_attempt_at: Option<String>,
    pub last_issue: Option<Issue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenStatus {
    Unknown,
    Expired,
    ExpiresSoon,
    Valid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Token {
    pub status: TokenStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub granted_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHealth {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_attempt_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_successful_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limited_until: Option<String>,
    pub cooling_down: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Health {
    /// The host's existing status survives unless the connection is connected.
    pub state: String,
    pub token: Token,
    pub sync: SyncHealth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidClock;
impl std::fmt::Display for InvalidClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Health projection requires a finite clock and non-negative warning window.")
    }
}
impl std::error::Error for InvalidClock {}

impl Connection {
    /// Describe a connection with no known expiry, scopes or prior attempts.
    pub fn new(status: impl Into<String>) -> Self {
        Self {
            connection_status: status.into(),
            token_expires_at: None,
            granted_scopes: None,
            rate_limited_until: None,
            last_successful_sync_at: None,
            last_sync_attempt_at: None,
            last_issue: None,
        }
    }

    /// Compute display state at an explicit instant. Timestamps with no zone
    /// use the supplied local time adapter. Retain unparseable strings in the
    /// display fields without deriving an expiration or cooldown from them.
    pub fn project(
        self,
        now_ms: f64,
        expiry_warning_window_ms: f64,
        local: &impl LocalTime,
    ) -> Result<Health, InvalidClock> {
        if !now_ms.is_finite()
            || !expiry_warning_window_ms.is_finite()
            || expiry_warning_window_ms < 0.0
        {
            return Err(InvalidClock);
        }
        let timestamp = |value: &Option<String>| {
            value
                .as_deref()
                .and_then(|s| ubeeq_ecmascript_date::parse(s, local))
                .filter(|v| v.is_finite())
        };
        let status = match timestamp(&self.token_expires_at) {
            None => TokenStatus::Unknown,
            Some(at) if at <= now_ms => TokenStatus::Expired,
            Some(at) if at - now_ms <= expiry_warning_window_ms => TokenStatus::ExpiresSoon,
            Some(_) => TokenStatus::Valid,
        };
        let cooling_down = timestamp(&self.rate_limited_until).is_some_and(|until| until > now_ms);
        let state = if self.connection_status != "connected" {
            self.connection_status
        } else if cooling_down {
            "rate_limited".into()
        } else if status == TokenStatus::Expired {
            "authentication_required".into()
        } else if status == TokenStatus::ExpiresSoon || self.last_issue.is_some() {
            "attention".into()
        } else {
            self.connection_status
        };
        Ok(Health {
            state,
            token: Token {
                status,
                expires_at: self.token_expires_at,
                granted_scopes: self.granted_scopes.unwrap_or_default(),
            },
            sync: SyncHealth {
                last_attempt_at: self.last_sync_attempt_at,
                last_successful_at: self.last_successful_sync_at,
                rate_limited_until: self.rate_limited_until,
                cooling_down,
            },
            issue: self.last_issue,
        })
    }
}
