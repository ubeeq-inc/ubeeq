//! Review and execute a selected-slot gallery order. The host supplies
//! authorized, consistent observations. These functions cannot grant access,
//! enqueue work, choose an account or send a provider request.
mod checkpoint;
mod dispatch;
pub use dispatch::{Readiness, ordered_gallery, readiness};
mod plan;
pub mod wire;
pub use checkpoint::{Attempt, Checkpoint, Next};

pub use plan::{Plan, plan};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Server-selected identifiers. Never derive Creator or tenant from a request body.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub account: &'a str,
}

/// Scoped records in source order. Supply only the selected account's
/// galleries and jobs and this Creator's Works and publications. The host
/// checks the home cell, authorization, holds and repository ownership.
#[derive(Clone, Copy)]
pub struct Inventory<'a> {
    pub works: &'a [Value],
    pub publications: &'a [Value],
    pub galleries: &'a [Value],
    pub jobs: &'a [Value],
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    InvalidInput,
    Conflict,
    PreflightBlocked,
    InvalidResponse,
    TemporarilyUnavailable,
    ReconciliationRequired,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Error {
    pub code: Kind,
    pub message: &'static str,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for Error {}
type Result<T> = std::result::Result<T, Error>;
const fn problem(code: Kind, message: &'static str) -> Error {
    Error { code, message }
}
fn id(s: &str, max: usize) -> bool {
    !s.is_empty()
        && crate::trim(s) == s
        && s.encode_utf16().count() <= max
        && !s.chars().any(char::is_control)
}
fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut result, "{byte:02x}").expect("write to String");
    }
    result
}
fn pending(job: &Value) -> bool {
    matches!(
        job["status"].as_str(),
        Some("queued" | "processing" | "retry_scheduled" | "rate_limited")
    )
}
fn write(job: &Value) -> bool {
    matches!(job["type"].as_str(), Some("publish" | "remote_update"))
}
fn featured(gallery: &Value) -> bool {
    gallery["name"]
        .as_str()
        .is_some_and(|name| crate::trim(name).eq_ignore_ascii_case("featured"))
}

impl Scope<'_> {
    fn valid(self) -> bool {
        [self.tenant, self.creator, self.account]
            .iter()
            .all(|s| id(s, 1024))
    }
    fn contains(self, v: &Value) -> bool {
        v.get("tenantId").is_none_or(|id| id == self.tenant)
            && v.get("creatorId").is_none_or(|id| id == self.creator)
            && v.get("externalAccountId")
                .is_none_or(|id| id == self.account)
    }
    fn job(self, v: &Value) -> bool {
        self.contains(v)
            && self.contains(&v["payload"])
            && v["externalSyncJobId"].as_str().is_some_and(|s| id(s, 1024))
    }
}
