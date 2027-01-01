//! Read-only display hints from a saved provider response. Missing observations
//! never become consent, permission to publish or evidence of a completed edit.
use super::trim;
use serde_json::{Value, json};

// A root field outranks its nested spelling. Only a missing or null field
// admits the same spelling under submission. Try later aliases after a type
// mismatch. This also preserves false, zero and empty arrays.
fn field<'a>(raw: &'a Value, name: &str) -> &'a Value {
    match &raw[name] {
        Value::Null => &raw["submission"][name],
        value => value,
    }
}

fn text<'a>(raw: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|name| field(raw, name).as_str())
        .find(|s| !trim(s).is_empty())
}

pub(super) fn flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(v) => Some(*v),
        Value::String(s) => match s.as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => match n.as_f64()? {
            1.0 => Some(true),
            0.0 => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Select the first nonblank description without rewriting markup.
/// Treat the result as untrusted text, including any HTML it contains.
pub fn description(raw: &Value) -> Option<&str> {
    text(
        raw,
        &[
            "description",
            "description_html",
            "artist_comments",
            "html",
            "excerpt",
        ],
    )
}

/// Select a single untrusted display candidate. The caller must check media
/// access and URL policy. Rejecting a thumbnail must never fall through to
/// an original or cause a network request.
pub fn preview_candidate(raw: &Value) -> Option<&str> {
    raw["thumbs"]
        .as_array()
        .and_then(|items| items.iter().find_map(|item| item["src"].as_str()))
        .or_else(|| raw["preview"]["src"].as_str())
        .or_else(|| raw["content"]["src"].as_str())
}

pub(super) const FLAGS: &[(&str, &[&str])] = &[
    ("feature", &["feature"]),
    (
        "allowComments",
        &["allows_comments", "allow_comments", "allowComments"],
    ),
    (
        "allowFreeDownload",
        &["allow_free_download", "allowFreeDownload"],
    ),
    ("addWatermark", &["add_watermark", "addWatermark"]),
    ("isMature", &["is_mature", "isMature"]),
    (
        "isAiGenerated",
        &[
            "is_ai_generated",
            "isAiGenerated",
            "ai_generated",
            "created_with_ai",
        ],
    ),
    ("noAi", &["noai", "noAI", "noAi", "no_ai"]),
];

/// Project only recorded display fields. Unknown values stay absent.
/// The submitted classification labels retain their order, including repeats.
pub fn options(raw: &Value) -> Value {
    let mut out = json!({});
    for &(name, aliases) in FLAGS {
        if let Some(v) = aliases.iter().find_map(|key| flag(field(raw, key))) {
            out[name] = Value::Bool(v);
        }
    }
    // Unlike labels, resolution is recorded only on the top-level response.
    let width = match &raw["display_resolution"] {
        Value::Null => &raw["displayResolution"],
        value => value,
    };
    if width.as_f64().is_some_and(|value| value > 0.0) {
        out["displayResolution"] = width.clone();
    }
    if let Some(level @ ("moderate" | "strict")) = text(raw, &["mature_level", "matureLevel"]) {
        out["matureLevel"] = json!(level);
    }
    if let Some(labels) = ["mature_classification", "matureClassification"]
        .iter()
        .find_map(|name| field(raw, name).as_array())
    {
        out["matureClassification"] =
            Value::Array(labels.iter().filter(|v| v.is_string()).cloned().collect());
    }
    out
}
