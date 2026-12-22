//! Creator content v1 portability. Parsing and preflight never confer
//! permission, activate external bindings or access a remote object.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod canonical;
mod export;
mod graph;
mod plan;
pub use export::Export;
pub use plan::{Slug, Target};

pub const SCHEMA: &str = "https://ubeeq.site/schemas/creator-export/v1";

/// Safe categories for applications. Never return the untrusted source
/// string, a credential, or the inventory consulted by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Budget,
    InvalidJson,
    InvalidManifest,
    ForeignRecord,
    Duplicate,
    Relationship,
    Credentials,
    Preparation,
    MissingInventory,
    InvalidTarget,
    InvalidSlugs,
    SlugLimit,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Creator content error: {self:?}")
    }
}
impl std::error::Error for Error {}
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub bytes: usize,
    pub nodes: usize,
    pub depth: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 10 * 1024 * 1024,
            nodes: 100_000,
            depth: 64,
        }
    }
}

/// Collision namespaces in the order used by the portable preflight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Resource {
    Work,
    Asset,
    Collection,
    SourceFile,
    Publication,
    PublicationIntent,
    IntegrationAccount,
}
impl Resource {
    pub const ALL: [Self; 7] = [
        Self::Work,
        Self::Asset,
        Self::Collection,
        Self::SourceFile,
        Self::Publication,
        Self::PublicationIntent,
        Self::IntegrationAccount,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::Asset => "asset",
            Self::Collection => "collection",
            Self::SourceFile => "sourceFile",
            Self::Publication => "publication",
            Self::PublicationIntent => "publicationIntent",
            Self::IntegrationAccount => "integrationAccount",
        }
    }
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn valid_id(s: &str) -> bool {
    !trim(s).is_empty() && s.encode_utf16().count() <= 500
}
fn id(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| valid_id(s))
        .ok_or(Error::InvalidManifest)
}
fn array<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    v[k].as_array()
        .map(Vec::as_slice)
        .ok_or(Error::InvalidManifest)
}
fn optional<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    if v.get(k).is_none() {
        Ok(&[])
    } else {
        array(v, k)
    }
}

/// Owns the complete input. The manifest and its attachment, storage and
/// provider references remain untrusted. Check destination access separately.
pub struct Parsed {
    manifest: Value,
    tenant: String,
    creator: String,
    ids: BTreeMap<Resource, Vec<String>>,
}
impl Parsed {
    pub fn manifest(&self) -> &Value {
        &self.manifest
    }
    pub fn into_manifest(self) -> Value {
        self.manifest
    }
    pub fn creator(&self) -> &str {
        &self.creator
    }
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
    pub fn ids(&self, kind: Resource) -> &[String] {
        self.ids.get(&kind).map(Vec::as_slice).unwrap_or_default()
    }
    pub fn counts(&self) -> Value {
        use Resource::*;
        let mut v = json!({"works":self.ids(Work).len(),"assets":self.ids(Asset).len(),
            "retainedAssets":self.manifest["retainedAssets"].as_array().map_or(0,Vec::len),"collections":self.ids(Collection).len()});
        if self.manifest.get("sourceFiles").is_some() {
            v["sourceFiles"] = json!(self.ids(SourceFile).len())
        }
        v
    }
    pub fn related_ids(&self) -> Value {
        use Resource::*;
        json!({"publications":self.ids(Publication),"publicationIntents":self.ids(PublicationIntent),"integrationAccounts":self.ids(IntegrationAccount)})
    }
}

/// The host must validate each draft and preset's announcement template,
/// media, timing and release-time policy. Date strings without explicit
/// timezone offsets are interpreted in UTC, as in the reference host.
pub fn parse(data: &[u8], announcement: impl Fn(&Value) -> bool) -> Result<Parsed> {
    parse_with_limits(data, Limits::default(), announcement)
}
pub fn parse_with_limits(
    data: &[u8],
    limits: Limits,
    announcement: impl Fn(&Value) -> bool,
) -> Result<Parsed> {
    if limits.bytes == 0 || limits.nodes == 0 || limits.depth == 0 || data.len() > limits.bytes {
        return Err(Error::Budget);
    }
    let mut manifest: Value = serde_json::from_slice(data).map_err(|_| Error::InvalidJson)?;
    let mut remaining = limits.nodes;
    structure(&mut manifest, 0, limits.depth, &mut remaining)?;
    graph::validate(manifest, announcement)
}

// Use JSON number semantics before validating revisions and comparing
// independently serialized copies of the same shared asset.
fn structure(v: &mut Value, depth: usize, max: usize, remaining: &mut usize) -> Result<()> {
    *remaining = remaining.checked_sub(1).ok_or(Error::Budget)?;
    if depth > max {
        return Err(Error::Budget);
    }
    match v {
        Value::Object(m) => {
            if m.len() > *remaining {
                return Err(Error::Budget);
            }
            for (k, child) in m {
                if matches!(k.as_str(), "__proto__" | "prototype" | "constructor") {
                    return Err(Error::InvalidManifest);
                }
                structure(child, depth + 1, max, remaining)?
            }
        }
        Value::Array(a) => {
            if a.len() > *remaining {
                return Err(Error::Budget);
            }
            for child in a {
                structure(child, depth + 1, max, remaining)?
            }
        }
        Value::Number(n) => {
            let value = n
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or(Error::InvalidJson)?;
            if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
                *v = json!(value as i64)
            } else if !n.is_f64() {
                *v = json!(value)
            }
        }
        _ => {}
    }
    Ok(())
}
