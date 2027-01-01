//! Read a page of activity for one imported post. A host must derive
//! the target from private history, confirm the actor's membership and
//! check pagination ancestry before requesting the page.
use super::{Discovery, ReadError, Source, VerifiedSources, valid_text};
use std::{future::Future, pin::Pin};
mod page;
pub use page::{Activity, Counts, Kind, Page, Reaction, ReactionType};
#[cfg(test)]
mod tests;

/// Private identifiers from the authorized post. The source URL is only
/// a reference. It must never determine the network destination.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub source_id: String,
    pub author_id: String,
    pub remote_id: String,
    pub source_url: Option<String>,
    pub provider_cursor: Option<String>,
    pub cursor: Option<String>,
}

#[derive(Clone)]
pub struct Request {
    discovery: Discovery,
    source: Source,
    target: Target,
}

pub struct Response {
    pub request: Request,
    pub page: Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Invalid {
    Target,
    Authorization,
    RepeatedCursor,
    TooLarge,
    Page,
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Target => "Invalid activity target.",
            Self::Authorization => "Activity authorization changed.",
            Self::RepeatedCursor => "The activity cursor did not advance.",
            Self::TooLarge => "The activity page exceeds its limits.",
            Self::Page => "Invalid activity data.",
        })
    }
}
impl std::error::Error for Invalid {}

fn display_url(v: &str) -> bool {
    v.len() <= 8192
        && !v.chars().any(char::is_control)
        && url::Url::parse(v).is_ok_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

fn authorized<'a>(sources: &'a VerifiedSources, target: &Target) -> Result<&'a Source, Invalid> {
    sources
        .get(&target.source_id)
        .filter(|s| s.authors.iter().any(|a| a.id == target.author_id))
        .ok_or(Invalid::Authorization)
}

impl Request {
    pub fn new(sources: &VerifiedSources, target: Target) -> Result<Self, Invalid> {
        if !valid_text(&target.remote_id, 2048)
            || target.cursor.as_ref().is_some_and(|v| !valid_text(v, 2048))
            || target
                .provider_cursor
                .as_ref()
                .is_some_and(|v| !valid_text(v, 8192))
            || target
                .source_url
                .as_deref()
                .is_some_and(|v| !display_url(v))
        {
            return Err(Invalid::Target);
        }
        let source = authorized(sources, &target)?.clone();
        Ok(Self {
            source,
            discovery: sources.request.clone(),
            target,
        })
    }
    pub fn discovery(&self) -> &Discovery {
        &self.discovery
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// Obtain a fresh listing after the read. Check both the request echoed
    /// by the reader and the currently authorized post before accepting data.
    pub fn verify(&self, response: Response, current: &VerifiedSources) -> Result<Page, Invalid> {
        let returned = response.request;
        if self.discovery != returned.discovery
            || self.target != returned.target
            || self.source.revision != returned.source.revision
            || current.request != self.discovery
            || authorized(current, &self.target)?.revision != self.source.revision
        {
            return Err(Invalid::Authorization);
        }
        response.page.validate(self.target.cursor.as_deref())?;
        Ok(response.page)
    }
}

pub type Reading<'a> = Pin<Box<dyn Future<Output = Result<Response, ReadError>> + Send + 'a>>;
/// Resolve credentials and the endpoint from verified host configuration.
/// Enforce response limits during transport, before constructing a page.
pub trait Reader: Send + Sync {
    fn activity<'a>(&'a self, request: &'a Request) -> Reading<'a>;
}
