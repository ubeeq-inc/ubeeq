//! Bounded historical preview. This is a read contract. A host still has to
//! check ownership, prior records, relationships, consent and authority before
//! saving candidates. A preview cannot grant access to a later write.
use super::{LocalTime, Provider, Scope, SourceKind, VerifiedSources, valid_text};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
mod post;

mod snapshot;
mod wire;
pub use post::{Observation, Post};
pub use wire::{Page, Reader, Reading, Request, Response};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Invalid {
    Scope,
    Source,
    Authorization,
    Cursor,
    RepeatedCursor,
    Post,
    Limit,
    Incomplete,
}
impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Scope => "Invalid preview scope.",
            Self::Source => "Invalid source identity.",
            Self::Authorization => "Preview authorization changed.",
            Self::Cursor => "Invalid preview cursor.",
            Self::RepeatedCursor => "The preview cursor did not advance.",
            Self::Post => "Invalid normalized preview post.",
            Self::Limit => "Preview page exceeds its limits.",
            Self::Incomplete => "The preview scan has not finished.",
        })
    }
}
impl std::error::Error for Invalid {}

#[derive(Default)]
pub struct Preview {
    pub candidates: Vec<Observation>,
    pub pages: u32,
    pub scanned: usize,
    pub examined: usize,
    pub excluded_authors: usize,
    pub excluded_reasons: BTreeMap<&'static str, usize>,
    pub continuation: Option<String>,
}

pub struct Scan<'a> {
    scope: Scope<'a>,
    request: Request,
    seen: HashSet<String>,
    keys: HashSet<String>,
    preview: Preview,
    done: bool,
    elapsed_ms: u64,
}

fn valid_cursor(cursor: &str) -> bool {
    valid_text(cursor, 8192) && !cursor.chars().any(char::is_control)
}

impl<'a> Scan<'a> {
    /// Resolve the continuation only from the caller's authorized, unexpired
    /// private preview. Never accept a raw provider cursor from a client.
    pub fn new(
        listing: &VerifiedSources,
        scope: Scope<'a>,
        cursor: Option<String>,
    ) -> Result<Self, Invalid> {
        let [id] = scope.sources() else {
            return Err(Invalid::Scope);
        };
        if scope.pages() > 25 || scope.candidates() > 200 {
            return Err(Invalid::Scope);
        }
        if cursor.as_deref().is_some_and(|s| !valid_cursor(s)) {
            return Err(Invalid::Cursor);
        }
        let source = listing.get(id).ok_or(Invalid::Authorization)?;
        if !scope
            .authors()
            .iter()
            .all(|id| source.authors.iter().any(|a| a.id == *id))
        {
            return Err(Invalid::Authorization);
        }
        let window = Arc::new(wire::Window::new(
            listing.request.clone(),
            source.clone(),
            scope.original().clone(),
        )?);
        let request = Request { window, cursor };
        Ok(Self {
            scope,
            request,
            seen: HashSet::new(),
            keys: HashSet::new(),
            preview: Preview::default(),
            done: false,
            elapsed_ms: 0,
        })
    }
    pub fn request(&self) -> Option<&Request> {
        (!self.done).then_some(&self.request)
    }

    /// Discard the entire scan on a failed response. A bounded read includes
    /// excluded and duplicate posts in its work counters. A partially examined
    /// page must resume immediately after the last examined post.
    pub fn accept(
        mut self,
        response: Response,
        elapsed_ms: u64,
        local: &impl LocalTime,
    ) -> Result<Self, Invalid> {
        if self.done || self.request != response.request {
            return Err(Invalid::Authorization);
        }
        if elapsed_ms < self.elapsed_ms {
            return Err(Invalid::Limit);
        }
        self.elapsed_ms = elapsed_ms;
        let Page {
            posts,
            cursor,
            post_cursors,
        } = response.page;
        let size = posts.len();
        if size > 1000 {
            return Err(Invalid::Limit);
        }
        if cursor.as_deref().is_some_and(|s| !valid_cursor(s))
            || post_cursors
                .as_ref()
                .is_some_and(|v| v.len() != size || v.iter().any(|s| !valid_cursor(s)))
        {
            return Err(Invalid::Cursor);
        }
        if let Some(current) = self.request.cursor() {
            self.seen.insert(current.to_owned());
        }
        if cursor.as_ref().is_some_and(|s| self.seen.contains(s)) {
            return Err(Invalid::RepeatedCursor);
        }
        let mut processed = 0;
        let mut before = false;
        let mut last = None;
        let budget = self.scope.candidates() as usize;
        for post in posts {
            if self.preview.candidates.len() >= budget {
                break;
            }
            let item = post.check(&self.request, &self.scope, local)?;
            before |= item.before_window;
            processed += 1;
            let observed = item.observation;
            last = observed.remote["remoteId"].as_str().map(str::to_owned);
            if !item.selected {
                self.preview.excluded_authors += 1;
                let reason = if observed.remote["attribution"]["kind"] == "system" {
                    "system_message"
                } else {
                    "author_excluded"
                };
                *self.preview.excluded_reasons.entry(reason).or_default() += 1;
            } else if self.keys.insert(observed.key.clone()) {
                self.preview.candidates.push(observed);
            }
        }
        let provider = self.request.discovery().provider;
        let next = if provider == Provider::Discord
            && self.request.source().kind != Some(SourceKind::Forum)
            && before
        {
            None
        } else if processed == size {
            cursor
        } else if let Some(points) = post_cursors {
            Some(
                points
                    .into_iter()
                    .nth(processed.checked_sub(1).ok_or(Invalid::Cursor)?)
                    .ok_or(Invalid::Cursor)?,
            )
        } else if provider == Provider::Tumblr {
            let offset = self
                .request
                .cursor()
                .unwrap_or("0")
                .parse::<u64>()
                .map_err(|_| Invalid::Cursor)?;
            Some(
                offset
                    .checked_add(processed as u64)
                    .filter(|n| *n <= 9_007_199_254_740_991)
                    .ok_or(Invalid::Cursor)?
                    .to_string(),
            )
        } else {
            Some(last.ok_or(Invalid::Cursor)?)
        };
        if next.as_ref().is_some_and(|s| self.seen.contains(s)) {
            return Err(Invalid::RepeatedCursor);
        }
        self.preview.pages += 1;
        self.preview.scanned += size;
        self.preview.examined += processed;
        self.done = next.is_none()
            || self.preview.pages >= self.scope.pages()
            || self.preview.scanned >= 1000
            || self.preview.candidates.len() >= budget
            || elapsed_ms >= u64::from(self.scope.elapsed_ms().min(60_000));
        if self.done {
            self.preview.continuation = next
        } else {
            self.request.cursor = next
        }
        Ok(self)
    }
    /// The listing must be rediscovered after the last read and checked with
    /// current tenant, cell, actor and grant information from the host.
    pub fn finish(self, current: &VerifiedSources) -> Result<Preview, Invalid> {
        if !self.done {
            return Err(Invalid::Incomplete);
        }
        if !self.request.current(current) {
            return Err(Invalid::Authorization);
        }
        Ok(self.preview)
    }
}
#[cfg(test)]
mod tests;
