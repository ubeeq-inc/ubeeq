//! A bounded provider failure. It carries no request URL, token, or payload.
//! Transience describes the cause. The caller still has to reconcile an
//! uncertain write before deciding whether to make another request.
use std::fmt;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum UploadFailure {
    Http(u16),
    InvalidOffset,
    InvalidTicket,
    UnverifiedPrivacy,
    Transport,
}

impl UploadFailure {
    pub fn status(self) -> Option<u16> {
        match self {
            Self::Http(status) => Some(status),
            Self::InvalidOffset | Self::InvalidTicket | Self::UnverifiedPrivacy => Some(502),
            Self::Transport => None,
        }
    }

    pub fn is_transient(self) -> bool {
        matches!(self, Self::Transport | Self::Http(408 | 429 | 500..=599))
    }
}

impl fmt::Display for UploadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(code) => write!(f, "Vimeo upload returned HTTP {code}"),
            Self::InvalidOffset => f.write_str("Invalid Vimeo upload offset"),
            Self::InvalidTicket => f.write_str("Invalid Vimeo upload ticket"),
            Self::UnverifiedPrivacy => f.write_str("Vimeo upload privacy was not verified"),
            Self::Transport => f.write_str("Vimeo upload response unavailable"),
        }
    }
}

impl std::error::Error for UploadFailure {}

#[cfg(test)]
mod tests {
    use super::UploadFailure::*;

    #[test]
    fn distinguishes_protocol_errors_from_transient_http_failures() {
        for failure in [InvalidTicket, InvalidOffset, Http(502)] {
            assert_eq!(failure.status(), Some(502));
        }
        for failure in [
            InvalidOffset,
            InvalidTicket,
            Http(307),
            Http(401),
            Http(409),
            Http(413),
        ] {
            assert!(!failure.is_transient());
        }
        for failure in [
            Transport,
            Http(408),
            Http(429),
            Http(500),
            Http(502),
            Http(503),
        ] {
            assert!(failure.is_transient());
        }
        assert_eq!(Transport.status(), None);
    }
}
