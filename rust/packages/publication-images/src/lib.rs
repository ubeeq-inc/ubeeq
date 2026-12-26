//! Publication image rules shared by authorized hosts. Inputs are the
//! server-loaded JSON records used by the core package. This crate has no
//! access to storage, user sessions, renderers or publishing destinations.
#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::fmt;

pub mod commands;
mod comparison;
mod identity;
mod resolver;
#[cfg(test)]
mod tests;

pub use comparison::{compare, validate_delivery, validate_review};
pub use identity::{canonical_json, fingerprint};
pub use resolver::resolve;

/// Stable failures use the public error codes. Messages contain no input data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotFound,
    InvalidSelection,
    InvalidRevision,
    InvalidEvidence,
    InvalidReview,
    InvalidJson,
}

impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "publication_not_found",
            Self::InvalidReview => "publication_image_unavailable",
            _ => "invalid_request",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "Publication not found.",
            Self::InvalidSelection => "Invalid image selection.",
            Self::InvalidRevision => "Invalid configuration revision.",
            Self::InvalidEvidence => "Invalid confirmed image evidence.",
            Self::InvalidReview => "A complete server-verified image review is required.",
            Self::InvalidJson => "Image settings must contain finite JSON values.",
        })
    }
}
impl std::error::Error for Error {}

pub const VARIANTS: [&str; 6] = [
    "original",
    "thumbnail",
    "reduced",
    "share",
    "share-alternate",
    "watermarked-original",
];

fn variant(v: &Value) -> bool {
    v.as_str().is_some_and(|s| VARIANTS.contains(&s))
}

/// Existing image IDs have a 200 UTF-16 unit bound and cannot have
/// leading or trailing ECMAScript whitespace.
pub fn is_identifier(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.encode_utf16().count() <= 200
            && s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
                == s
            && !s.bytes().any(|b| b < 32 || b == 127)
    })
}

fn safe_integer(value: &Value) -> Option<u64> {
    value
        .as_f64()
        .filter(|n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(n))
        .map(|n| n as u64)
}

fn revision(row: &Value, name: &str) -> Result<Option<u64>, Error> {
    row.get(name)
        .map(|v| safe_integer(v).ok_or(Error::InvalidRevision))
        .transpose()
}

/// An absent legacy revision is zero. Explicit null is invalid.
pub fn configuration_revision(publication: &Value) -> Result<u64, Error> {
    Ok(revision(publication, "configurationRevision")?.unwrap_or(0))
}

/// Default selection for publications created before image overrides.
pub fn inherited_selection() -> Value {
    json!({"schemaVersion":1,"variant":{"mode":"inherit"},"watermark":{"mode":"inherit"},"context":{"mode":"inherit"}})
}

fn exact(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| obj.len() == keys.len() && keys.iter().all(|k| obj.contains_key(*k)))
}

fn inherited(value: &Value) -> bool {
    value["mode"] == "inherit" && exact(value, &["mode"])
}

/// Validate only the public selection schema. The caller must provide
/// its own watermark validator and return the normalized public settings.
pub fn validate_selection(
    input: &Value,
    validate_watermark: &impl Fn(&Value) -> Result<Value, Error>,
) -> Result<Value, Error> {
    let choice = &input["variant"];
    let mark = &input["watermark"];
    let context = &input["context"];
    if !exact(input, &["schemaVersion", "variant", "watermark", "context"])
        || safe_integer(&input["schemaVersion"]) != Some(1)
        || !(inherited(choice)
            || choice["mode"] == "override"
                && exact(choice, &["mode", "value"])
                && variant(&choice["value"]))
        || !(inherited(mark) || mark["mode"] == "override" && exact(mark, &["mode", "value"]))
        || !(inherited(context)
            || context["mode"] == "collection"
                && exact(context, &["mode", "collectionId"])
                && is_identifier(&context["collectionId"]))
    {
        return Err(Error::InvalidSelection);
    }
    let mut selection = input.clone();
    selection["schemaVersion"] = json!(1);
    if mark["mode"] == "override" {
        selection["watermark"]["value"] = validate_watermark(&mark["value"])?;
    }
    canonical_json(&selection)?;
    Ok(selection)
}
