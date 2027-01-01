//! Normalization for a full DeviantArt publishing preference replacement.
//! A normalized target is a preference only. It grants no permission to
//! upload, publish, notify an audience or alter existing drafts.
use crate::{gallery::publication_form, trim, whitespace};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Preserve an explicit target. A record without a choice is a draft.
/// A malformed or unknown choice must be reviewed before it can be used.
pub fn target(preset: &Value) -> Result<&'static str, &'static str> {
    if !preset.is_object() {
        return Err("Choose valid publishing settings.");
    }
    match preset.get("targetStatus") {
        None => Ok("draft"),
        Some(v) if v == "draft" => Ok("draft"),
        Some(v) if v == "published" => Ok("published"),
        _ => Err("Choose Draft or Published."),
    }
}

fn tag(text: &str) -> String {
    // The full preset historically clamps to 64 UTF-16 units. Do not
    // split a surrogate pair when truncating an astral character.
    let mut value = String::new();
    let mut units = 0;
    let mut separator = false;
    for ch in trim(text).chars() {
        if whitespace(ch) {
            separator = true;
            continue;
        }
        if separator {
            if units == 64 {
                break;
            }
            value.push('_');
            units += 1;
            separator = false;
        }
        units += ch.len_utf16();
        if units > 64 {
            break;
        }
        value.push(ch);
    }
    value
}

fn selection(items: &Value, tags: bool) -> Vec<String> {
    let mut unique = BTreeSet::new();
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|text| {
            if tags {
                tag(text)
            } else {
                trim(text).to_owned()
            }
        })
        .filter(|s| !s.is_empty() && unique.insert(s.clone()))
        // Keep the first excess gallery so the validator can report it.
        .take(if tags { 30 } else { 161 })
        .collect()
}

/// Return only supported provider preferences for a complete replacement.
/// The caller supplies the Featured default used by its editor. Keep
/// host-specific fields such as file selection and title rules outside
/// this result. Use [crate::defaults] for partial tag or label edits.
pub fn normalize(body: &Value, featured_default: bool) -> Result<Value, &'static str> {
    let target = target(body)?;
    let feature = match body.get("feature") {
        Some(v) => v.as_bool().ok_or("Featured must be enabled or disabled.")?,
        None => featured_default,
    };
    let galleries = selection(&body["galleryExternalCollectionIds"], false);
    publication_form(&galleries, feature).map_err(|e| e.message)?;
    let width = body["displayResolution"].as_f64().and_then(|n| {
        [400, 600, 800, 900, 1024, 1280, 1600, 1920]
            .into_iter()
            .find(|px| f64::from(*px) == n)
    });
    let mature = body["isMature"] == true;
    let mut seen = BTreeSet::new();
    let mut classes = Vec::new();
    if mature {
        for class in body["matureClassification"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if matches!(
                class,
                "nudity" | "sexual" | "gore" | "language" | "ideology"
            ) && seen.insert(class)
            {
                classes.push(class);
            }
        }
    }
    let mut result = json!({
        "defaultTags":selection(&body["defaultTags"],true),
        "galleryExternalCollectionIds":galleries,
        "feature":feature,
        "targetStatus":target,
        "allowFreeDownload":body["allowFreeDownload"]==true,
        "addWatermark":width.is_some() && body["addWatermark"]==true,
        "isMature":mature,
        "matureLevel":if body["matureLevel"]=="strict" {"strict"}else{"moderate"},
        "matureClassification":classes,
        "isAiGenerated":body["isAiGenerated"]==true,
        "noAi":body["noAi"]==true,
    });
    if let Some(px) = width {
        result["displayResolution"] = json!(px);
    }
    Ok(result)
}
