//! Read-only discovery boundary. Provider clients and credentials stay with
//! the adapter. The host verifies permissions before and after each await.
use std::{collections::HashSet, future::Future, pin::Pin};

use super::{Invalid, valid_text};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Provider {
    Tumblr,
    Discord,
    DeviantArt,
}
impl Provider {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tumblr => "tumblr",
            Self::Discord => "discord",
            Self::DeviantArt => "deviantart",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Forum,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Container {
    pub kind: String,
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Author {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance_only: Option<bool>,
}

/// Display data only. Do not embed credentials, private links, raw provider
/// responses or the metadata used internally to authorize subsequent reads.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SourceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    pub id: String,
    pub provider: Provider,
    pub connection_id: String,
    pub label: String,
    pub containers: Vec<Container>,
    pub authors: Vec<Author>,
    pub revision: String,
}

/// Only trusted host context belongs here. A discovery is never authority for
/// a write. Opaque revisions bind the actual grant and the acting membership.
#[derive(Clone, PartialEq, Eq)]
pub struct Discovery {
    pub tenant_id: String,
    pub cell_id: String,
    pub creator_id: String,
    pub actor_id: String,
    pub provider: Provider,
    pub connection_id: String,
    pub authorization_revision: String,
}

pub struct Sources {
    pub request: Discovery,
    pub items: Vec<Source>,
}

#[derive(Serialize)]
pub struct VerifiedSources {
    #[serde(skip)]
    pub(crate) request: Discovery,
    items: Vec<Source>,
}

impl VerifiedSources {
    pub fn items(&self) -> &[Source] {
        &self.items
    }
    pub fn get(&self, id: &str) -> Option<&Source> {
        self.items.iter().find(|source| source.id == id)
    }
}

impl Discovery {
    pub fn validate(&self) -> Result<(), Invalid> {
        if [
            &self.tenant_id,
            &self.cell_id,
            &self.creator_id,
            &self.actor_id,
            &self.connection_id,
            &self.authorization_revision,
        ]
        .iter()
        .all(|s| valid_text(s, 500))
        {
            Ok(())
        } else {
            Err(Invalid::Sources)
        }
    }

    /// Reject the entire batch on an ambiguous identity or scope mismatch.
    /// The request context is deliberately excluded from the wire result.
    pub fn verify(&self, response: Sources) -> Result<VerifiedSources, Invalid> {
        self.validate()?;
        if response.request != *self || response.items.len() > 1000 {
            return Err(Invalid::Sources);
        }
        let mut seen = HashSet::new();
        let mut budget = 4 * 1024 * 1024;
        for source in &response.items {
            let mut authors = HashSet::new();
            if self.provider != source.provider
                || self.connection_id != source.connection_id
                || source
                    .creator_id
                    .as_ref()
                    .is_some_and(|v| v != &self.creator_id)
                || !valid_text(&source.id, 500)
                || !seen.insert(&source.id)
                || !valid_text(&source.revision, 500)
                || source.containers.is_empty()
                || source.containers.len() > 25
                || source
                    .containers
                    .iter()
                    .any(|c| !valid_text(&c.kind, 100) || !valid_text(&c.id, 500))
                || source.authors.is_empty()
                || source.authors.len() > 1000
                || source.authors.iter().any(|a| {
                    !valid_text(&a.id, 500) || !authors.insert(&a.id) || a.label.len() > 8192
                })
                || source.label.len() > 8192
                || source.notice.as_ref().is_some_and(|v| v.len() > 8192)
                || source
                    .identifier
                    .as_ref()
                    .is_some_and(|v| !valid_text(v, 500))
            {
                return Err(Invalid::Sources);
            }
            let size = crate::bounded::measured(source, budget).ok_or(Invalid::Sources)?;
            budget = usize::checked_sub(budget, size + 1).ok_or(Invalid::Sources)?;
        }
        Ok(VerifiedSources {
            request: response.request,
            items: response.items,
        })
    }
}

/// No provider-supplied URLs, response bodies or secrets in failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    AuthorizationRequired,
    ContentIntentRequired,
    SourceUnavailable,
    InvalidResponse,
    ReconciliationRequired,
    RateLimited { retry_after_seconds: Option<u32> },
}

pub type Listing<'a> = Pin<Box<dyn Future<Output = Result<Sources, ReadError>> + Send + 'a>>;

/// A reader must scope the credential and remote identity to this exact
/// request, enforce read permissions and bound the response before decoding.
pub trait SourceReader: Send + Sync {
    fn sources<'a>(&'a self, request: &'a Discovery) -> Listing<'a>;
}
