//! A page request belongs to one verified listing and immutable window.
//! Provider clients supply bounded, normalized data. Transport credentials,
//! auxiliary retrieval links and raw response bodies remain in the adapter.
use super::{Invalid, Post};
use crate::{Discovery, Provider, ReadError, Source, VerifiedSources};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};

#[derive(PartialEq, Eq)]
pub(super) struct Window {
    pub discovery: Discovery,
    pub source: Source,
    pub scope: Value,
    containers: Vec<(String, String)>,
}
impl Window {
    pub(super) fn new(discovery: Discovery, source: Source, scope: Value) -> Result<Self, Invalid> {
        let mut containers: Vec<_> = source
            .containers
            .iter()
            .map(|c| (c.kind.clone(), c.id.clone()))
            .collect();
        containers.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        if containers.len() > 8 || containers.windows(2).any(|p| p[0].0 == p[1].0) {
            return Err(Invalid::Source);
        }
        Ok(Self {
            discovery,
            source,
            scope,
            containers,
        })
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub(super) window: Arc<Window>,
    pub(super) cursor: Option<String>,
}
impl Request {
    pub fn discovery(&self) -> &Discovery {
        &self.window.discovery
    }
    pub fn source(&self) -> &Source {
        &self.window.source
    }
    pub fn scope(&self) -> &Value {
        &self.window.scope
    }
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub(super) fn current(&self, listing: &VerifiedSources) -> bool {
        self.discovery() == &listing.request
            && listing.get(&self.source().id) == Some(self.source())
    }

    // The stable identity matches importedSourceKey and deliberately omits
    // the connection ID. Reconnecting cannot create a second remote item.
    pub(super) fn key(&self, remote_id: &str) -> Result<String, Invalid> {
        let ctx = self.discovery();
        let origin = match ctx.provider {
            Provider::Tumblr => "https://api.tumblr.com",
            Provider::Discord => "https://discord.com",
            Provider::DeviantArt => "https://www.deviantart.com",
        };
        serde_json::to_string(&json!([
            ctx.tenant_id,
            ctx.creator_id,
            ctx.provider,
            origin,
            self.window.containers,
            remote_id
        ]))
        .map_err(|_| Invalid::Post)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Page {
    pub posts: Vec<Post>,
    pub cursor: Option<String>,
    pub post_cursors: Option<Vec<String>>,
}
pub struct Response {
    pub request: Request,
    pub page: Page,
}
pub type Reading<'a> = Pin<Box<dyn Future<Output = Result<Response, ReadError>> + Send + 'a>>;

/// Recheck grant identity and limits for the request. Use the configured
/// provider origin and treat a continuation solely as an opaque checkpoint.
pub trait Reader: Send + Sync {
    fn page<'a>(&'a self, request: &'a Request) -> Reading<'a>;
}
