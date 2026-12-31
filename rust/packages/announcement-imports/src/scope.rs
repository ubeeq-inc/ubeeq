use std::collections::HashSet;

use super::{Invalid, LocalTime, valid_text};
use serde_json::Value;
use ubeeq_ecmascript_date::parse;

fn ids(value: &Value, maximum: usize) -> Option<Vec<&str>> {
    let rows = value.as_array()?;
    if rows.is_empty() || rows.len() > maximum {
        return None;
    }
    let mut seen = HashSet::new();
    rows.iter()
        .map(|row| {
            let s = row.as_str()?;
            (valid_text(s, 500) && seen.insert(s)).then_some(s)
        })
        .collect()
}

fn bounded(n: &Value, maximum: u32) -> Option<u32> {
    let n = n.as_f64()?;
    (n >= 1.0 && n <= f64::from(maximum) && n.fract() == 0.0).then_some(n as u32)
}

/// Validated wire scope with a half-open UTC millisecond interval.
/// Keep the original value for persisted selection and continuation comparison.
#[derive(Debug)]
pub struct Scope<'a> {
    original: &'a Value,
    from: i64,
    to: i64,
    sources: Vec<&'a str>,
    authors: Vec<&'a str>,
    pages: u32,
    candidates: u32,
    elapsed_ms: u32,
}

impl<'a> Scope<'a> {
    pub fn validate(value: &'a Value, local: &impl LocalTime) -> Result<Self, Invalid> {
        let date = |key: &str| parse(value[key].as_str()?, local).map(|t| t as i64);
        let from = date("from").ok_or(Invalid::Scope)?;
        let to = date("to").ok_or(Invalid::Scope)?;
        let days: i64 = match value.get("paginationOrder") {
            None => 366,
            Some(v) if v == "newest_first" => 36600,
            _ => return Err(Invalid::Scope),
        };
        if from >= to
            || to - from > days * 86_400_000
            || value.get("includeReplies").is_some_and(|v| !v.is_boolean())
            || [
                "includeAttachments",
                "includeAttributedMaterial",
                "includeMetadataOnly",
            ]
            .iter()
            .any(|k| !value[*k].is_boolean())
        {
            return Err(Invalid::Scope);
        }
        let limits = &value["limits"];
        Ok(Self {
            original: value,
            from,
            to,
            sources: ids(&value["sourceIds"], 25).ok_or(Invalid::Scope)?,
            authors: ids(&value["authorIds"], 100).ok_or(Invalid::Scope)?,
            pages: bounded(&limits["pages"], 100).ok_or(Invalid::Scope)?,
            candidates: bounded(&limits["candidates"], 1000).ok_or(Invalid::Scope)?,
            elapsed_ms: bounded(&limits["elapsedMilliseconds"], 300000).ok_or(Invalid::Scope)?,
        })
    }

    pub fn original(&self) -> &'a Value {
        self.original
    }
    pub fn window(&self) -> std::ops::Range<i64> {
        self.from..self.to
    }
    pub fn sources(&self) -> &[&'a str] {
        &self.sources
    }
    pub fn authors(&self) -> &[&'a str] {
        &self.authors
    }
    pub fn pages(&self) -> u32 {
        self.pages
    }
    pub fn candidates(&self) -> u32 {
        self.candidates
    }
    pub fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }
    pub fn attachments(&self) -> bool {
        self.original["includeAttachments"] == true
    }

    /// The caller has already bound the source, identity and provider.
    /// This only evaluates the candidate filters inside that source.
    pub fn excludes(&self, item: Candidate<'_>) -> Option<Exclusion> {
        if item.kind == "system" {
            return Some(Exclusion::SystemMessage);
        }
        if !self.authors.contains(&item.author_id)
            || match item.kind {
                "original" => false,
                "reply" => self.original["includeReplies"] != true,
                _ => self.original["includeAttributedMaterial"] != true,
            }
        {
            return Some(Exclusion::AuthorExcluded);
        }
        let metadata = self.original["includeMetadataOnly"] == true;
        if item
            .posted_ms
            .map_or(!metadata, |time| !self.window().contains(&time))
        {
            return Some(Exclusion::OutsideDateScope);
        }
        match item.completeness {
            "unavailable" => Some(Exclusion::SourceUnavailable),
            "metadata_only" if !metadata => Some(Exclusion::MetadataSelectionRequired),
            _ => None,
        }
    }
}

/// Facts from a normalized remote record. Use None for an explicitly
/// undated record. A malformed timestamp must be rejected by the adapter.
pub struct Candidate<'a> {
    pub author_id: &'a str,
    pub kind: &'a str,
    pub posted_ms: Option<i64>,
    pub completeness: &'a str,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exclusion {
    SystemMessage,
    AuthorExcluded,
    OutsideDateScope,
    SourceUnavailable,
    MetadataSelectionRequired,
}

pub struct ExpectedPreview<'a> {
    pub tenant_id: &'a str,
    pub owner_id: &'a str,
    pub requested_by_user_id: &'a str,
    pub connection_id: &'a str,
    pub authorization_revision: &'a str,
    pub selected_source_keys: &'a Value,
    pub now_ms: i64,
}

/// Validate an unexpired private preview against fresh server context and the
/// exact selected keys. The caller still owns membership checks, confirmation
/// and the atomic idempotency and job write.
pub fn require_preview<'a>(
    binding: &'a Value,
    expected: ExpectedPreview<'_>,
    local: &impl LocalTime,
) -> Result<Scope<'a>, Invalid> {
    let scope = Scope::validate(&binding["scope"], local)?;
    let fields = [
        ("tenantId", expected.tenant_id),
        ("ownerId", expected.owner_id),
        ("requestedByUserId", expected.requested_by_user_id),
        ("connectionId", expected.connection_id),
        ("authorizationRevision", expected.authorization_revision),
    ];
    let expires = binding["expiresAt"]
        .as_str()
        .and_then(|v| parse(v, local))
        .ok_or(Invalid::Preview)?;
    let selected = expected
        .selected_source_keys
        .as_array()
        .ok_or(Invalid::Preview)?;
    if binding["id"].as_str().is_none_or(str::is_empty)
        || fields
            .iter()
            .any(|(key, v)| v.is_empty() || binding[*key] != *v)
        || expected.now_ms.unsigned_abs() > 8_640_000_000_000_000
        || expires <= expected.now_ms as f64
        || selected.is_empty()
        || selected.len() > scope.candidates as usize
    {
        return Err(Invalid::Preview);
    }
    let keys = binding["candidateSourceKeys"]
        .as_array()
        .ok_or(Invalid::Preview)?;
    let mut allowed = HashSet::new();
    for key in keys {
        allowed.insert(
            key.as_str()
                .filter(|s| !s.is_empty())
                .ok_or(Invalid::Preview)?,
        );
    }
    for key in selected {
        if !allowed.remove(key.as_str().ok_or(Invalid::Preview)?) {
            return Err(Invalid::Preview);
        }
    }
    Ok(scope)
}
