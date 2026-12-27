//! Storage-free counterparts of the website helpers from `@ubeeq/core`.
//! Pass the authorized website revision. Routes alone do not establish
//! ownership, read access, media rights or permission to publish.
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashSet;
mod addresses;
mod appearance;
mod embedding;
mod galleries;
mod history;
mod pages;
pub use addresses::{website_external_url, website_path};
pub use embedding::{website_embed_code, website_embedding_origins, website_frame_ancestors};
pub use galleries::{resolve_website_gallery, website_named_gallery_path};
pub use history::website_historical_redirects;

/// Stable machine code and user-facing message. Never include input URLs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebsiteError {
    pub code: &'static str,
    pub message: String,
}
impl std::fmt::Display for WebsiteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for WebsiteError {}
type Result<T> = std::result::Result<T, WebsiteError>;

fn issue(code: &'static str, message: impl Into<String>) -> WebsiteError {
    WebsiteError {
        code,
        message: message.into(),
    }
}
fn space(c: char) -> bool {
    c == '\u{feff}' || c != '\u{85}' && c.is_whitespace()
}
fn named(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim_matches(space).is_empty())
}
fn length(s: &str) -> usize {
    s.encode_utf16().count()
}
fn short(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| length(s) <= max)
}
fn identifier(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (1..=160).contains(&s.len())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':'))
    })
}
fn safe_integer(n: &Value, min: u64) -> bool {
    n.as_f64().is_some_and(|num| {
        num.fract() == 0.0 && num >= min as f64 && num <= 9_007_199_254_740_991.0
    })
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn optional_list<'a>(v: &'a Value, key: &str, err: fn() -> WebsiteError) -> Result<&'a [Value]> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(rows) => rows.as_array().map(Vec::as_slice).ok_or_else(err),
    }
}

fn identity(site: &Value) -> Result<()> {
    let locale = site["locale"].as_str().is_some_and(|locale| {
        let mut parts = locale.split('-');
        parts.next().is_some_and(|s| {
            (2..=3).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphabetic())
        }) && parts
            .all(|s| (2..=8).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric()))
    });
    if !["id", "workspaceId", "creatorIdentityId"]
        .iter()
        .all(|k| site[*k].as_str().is_some_and(|s| !s.is_empty()))
        || !safe_integer(&site["revision"], 1)
        || !named(&site["title"])
        || !locale
    {
        return Err(issue(
            "invalid_website",
            "Website identity, revision, title and locale are required.",
        ));
    }
    let mut contributors = HashSet::new();
    if let Some(members) = site.get("contributingCreatorIds") {
        let members = members.as_array().ok_or_else(|| {
            issue(
                "invalid_contributors",
                "Choose up to 50 distinct contributing creator identities.",
            )
        })?;
        if members.len() > 50
            || members.iter().any(|id| {
                !identifier(id) || id == &site["creatorIdentityId"] || !contributors.insert(id)
            })
        {
            return Err(issue(
                "invalid_contributors",
                "Choose up to 50 distinct contributing creator identities.",
            ));
        }
    }
    if let Some(items) = site.get("editingCreatorIds") {
        let editors = items.as_array().ok_or_else(|| {
            issue(
                "invalid_contributors",
                "Website editors must be connected contributing identities.",
            )
        })?;
        let mut seen = HashSet::new();
        if editors
            .iter()
            .any(|id| !contributors.contains(id) || !seen.insert(id))
        {
            return Err(issue(
                "invalid_contributors",
                "Website editors must be connected contributing identities.",
            ));
        }
    }
    Ok(())
}

/// Validate an entire candidate revision before saving. Return page paths
/// in input order, reserving gallery and redirect locations separately.
pub fn website_routes(site: &Value) -> Result<IndexMap<String, String>> {
    routing(site, true)
}
fn routing(site: &Value, check_redirects: bool) -> Result<IndexMap<String, String>> {
    identity(site)?;
    embedding::validate(site)?;
    let base = &site["basePath"];
    website_path(base.as_str().ok_or_else(|| {
        issue(
            "invalid_path",
            "Paths cannot contain encoding, whitespace, query strings, fragments, or backslashes.",
        )
    })?)?;
    if truthy(&site["publicBaseUrl"]) {
        let url = addresses::external(&site["publicBaseUrl"], false)?;
        if !addresses::root(&url) {
            return Err(issue(
                "invalid_url",
                "Public base URL must be an origin; configure the base path separately.",
            ));
        }
    }
    appearance::validate(site)?;
    galleries::validate(site)?;
    pages::routes(site, check_redirects)
}
