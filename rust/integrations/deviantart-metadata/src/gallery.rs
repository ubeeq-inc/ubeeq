//! URL-encoded gallery fields. An explicit request for a restricted
//! destination cannot fall through to regular folder creation.
pub mod presentation;
use crate::trim;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use url::form_urlencoded::Serializer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GalleryCapabilities {
    pub regular_creation: bool,
    pub subgallery_creation: bool,
    pub premium_creation: bool,
    pub watchers_only_creation: bool,
    pub featured_on_publish: bool,
}

/// Supported form shapes, independent of the rights of any actual user.
pub const CAPABILITIES: GalleryCapabilities = GalleryCapabilities {
    regular_creation: true,
    subgallery_creation: true,
    premium_creation: false,
    watchers_only_creation: false,
    featured_on_publish: true,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GalleryError {
    pub code: &'static str,
    pub message: &'static str,
}
impl fmt::Display for GalleryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for GalleryError {}

fn invalid(message: &'static str) -> GalleryError {
    GalleryError {
        code: "invalid_gallery",
        message,
    }
}
pub(crate) fn identifier(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-'))
}

pub(crate) fn valid_reply(status: u16, body: &Value) -> bool {
    status == 200
        && body.is_object()
        && ["error", "error_code", "error_description", "errors"]
            .iter()
            .all(|k| body[*k].is_null())
        && body.get("success").is_none_or(|v| v == true)
        && body.get("status").is_none_or(|v| v == "success")
}

fn folder_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Preserve the existing name trimming, UTF-16 length limits and field
/// ordering. An empty description and a missing description are distinct.
pub fn create_form(input: &Value) -> Result<String, GalleryError> {
    if let Some(kind) = input.get("kind") {
        match kind.as_str() {
            Some("premium" | "watchers_only") => {
                return Err(GalleryError {
                    code: "unsupported_gallery",
                    message: "Create Premium and Watchers-Only galleries on DeviantArt, then synchronize the account.",
                });
            }
            Some("regular") => {}
            _ => return Err(invalid("Choose a supported gallery type.")),
        }
    }
    let name = input
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.bytes().any(|b| b.is_ascii_control()))
        .map(trim)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 50)
        .ok_or_else(|| invalid("Enter a gallery name of up to 50 characters."))?;
    let mut form = Serializer::new(String::new());
    form.append_pair("folder", name);
    if let Some(description) = input.get("description") {
        let value = description
            .as_str()
            .filter(|v| v.encode_utf16().count() <= 10_000)
            .ok_or_else(|| {
                invalid("Gallery descriptions must contain at most 10,000 characters.")
            })?;
        form.append_pair("description", value);
    }
    if let Some(parent) = input.get("parentFolderId") {
        let value = parent
            .as_str()
            .filter(|v| folder_id(v))
            .ok_or_else(|| invalid("Choose a valid parent gallery."))?;
        form.append_pair("parent_folderid", value);
    }
    Ok(form.finish())
}

/// Preserve first occurrence order and validate the limit before deduplication.
/// The host must explicitly supply its reviewed Featured selection.
pub fn publication_form(ids: &[String], feature: bool) -> Result<String, GalleryError> {
    if ids.len() > 160
        || ids
            .iter()
            .any(|id| id.is_empty() || trim(id) != id || id.encode_utf16().count() > 200)
    {
        return Err(invalid(
            "Choose valid gallery destinations and a Featured setting.",
        ));
    }
    if !feature && ids.is_empty() {
        return Err(invalid(
            "Choose at least one gallery or include the work in Featured.",
        ));
    }
    let mut form = Serializer::new(String::new());
    form.append_pair("feature", if feature { "true" } else { "false" });
    let mut seen = BTreeSet::new();
    for id in ids {
        if seen.insert(id) {
            form.append_pair("galleryids[]", id);
        }
    }
    Ok(form.finish())
}
