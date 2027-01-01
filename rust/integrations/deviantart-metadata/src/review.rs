//! Compare only fields in a reviewed edit. A comparison is evidence for
//! the caller. It never approves a write or proves identity or freshness.
use crate::{description, display, trim};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// An omitted or contradictory provider value stays unknown. Mature
/// subsettings are inactive when the edit explicitly switches that label off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Matches,
    Differs,
    Unknown,
    Inactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub field: &'static str,
    pub state: State,
}

fn compare<T: PartialEq>(expected: T, found: Option<T>) -> State {
    match found {
        None => State::Unknown,
        Some(v) if expected == v => State::Matches,
        Some(_) => State::Differs,
    }
}

// A preview can display the preferred spelling of an option. Stronger
// evidence is needed to verify it after a write. Check every supplied alias.
fn observed<T: PartialEq>(
    raw: &Value,
    keys: &[&str],
    parse: impl Fn(&Value) -> Option<T>,
) -> Option<T> {
    let mut found = None;
    for scope in [raw, &raw["submission"]] {
        for &key in keys {
            if let Some(v) = scope.get(key).filter(|v| !v.is_null()) {
                let next = parse(v)?;
                if found.as_ref().is_some_and(|old| *old != next) {
                    return None;
                }
                found = Some(next);
            }
        }
    }
    found
}

fn tags<'a>(values: impl Iterator<Item = &'a Value>) -> Option<BTreeSet<String>> {
    let mut unique = BTreeSet::new();
    for value in values {
        let label = trim(value.as_str()?);
        if !label.is_empty() {
            unique.insert(label.to_lowercase());
        }
    }
    Some(unique)
}

fn tag_list(value: &Value) -> Option<BTreeSet<String>> {
    tags(value.as_array()?.iter())
}

fn classifications(v: &Value) -> Option<BTreeSet<String>> {
    match v {
        Value::String(_) => tags(std::iter::once(v)),
        Value::Object(keys)
            if keys
                .keys()
                .all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())) =>
        {
            tags(keys.values())
        }
        _ => tag_list(v),
    }
}

fn resolution(v: &Value) -> Option<u64> {
    const WIDTHS: [u64; 9] = [0, 400, 600, 800, 900, 1024, 1280, 1600, 1920];
    let code = if let Some(s) = v.as_str() {
        let s = trim(s);
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()?
    } else {
        v.as_u64()?
    };
    match code {
        0..=8 => Some(WIDTHS[code as usize]),
        _ if code <= 9_007_199_254_740_991 => Some(code),
        _ => None,
    }
}

const BAD: &str = "A reviewed metadata field is invalid.";

/// Compare the requested fields to a fresh response for the same object.
/// Titles and descriptions use the plain description transport. Gallery
/// memberships require separate observations of the previous and desired
/// galleries. A summary list on the object is insufficient evidence.
pub fn fields(remote: &Value, update: &Value) -> Result<Vec<Check>, &'static str> {
    const NAMES: [&str; 13] = [
        "title",
        "description",
        "tags",
        "allowComments",
        "allowFreeDownload",
        "addWatermark",
        "isMature",
        "matureLevel",
        "matureClassification",
        "isAiGenerated",
        "noAi",
        "displayResolution",
        "collectionExternalIds",
    ];
    let command = update.as_object().ok_or(BAD)?;
    if command.is_empty() || command.keys().any(|k| !NAMES.contains(&k.as_str())) {
        return Err(BAD);
    }
    if !remote.is_object() {
        return Err("A provider observation is required.");
    }
    let raw = &remote["rawMetadata"];
    let active = command.get("isMature") != Some(&Value::Bool(false));
    let mut results = Vec::with_capacity(command.len());
    for field in NAMES {
        let Some(expected) = command.get(field) else {
            continue;
        };
        let state = match field {
            "title" => compare(
                description::title(expected.as_str().ok_or(BAD)?),
                remote["title"].as_str().map(description::title),
            ),
            "description" => compare(
                description::plain_text(expected.as_str().ok_or(BAD)?)?,
                remote["description"]
                    .as_str()
                    .map(description::plain_text)
                    .transpose()?,
            ),
            "tags" => compare(tag_list(expected).ok_or(BAD)?, tag_list(&remote["tags"])),
            "matureLevel" => {
                let required = expected.as_str().ok_or(BAD)?;
                if !active {
                    State::Inactive
                } else {
                    let level = observed(raw, &["mature_level", "matureLevel"], |v| {
                        let s = trim(v.as_str()?);
                        (!s.is_empty()).then(|| s.to_owned())
                    });
                    compare(required, level.as_deref())
                }
            }
            "matureClassification" => {
                let labels = tag_list(expected).ok_or(BAD)?;
                if !active {
                    State::Inactive
                } else {
                    compare(
                        labels,
                        observed(
                            raw,
                            &["mature_classification", "matureClassification"],
                            classifications,
                        ),
                    )
                }
            }
            "displayResolution" => {
                let width = if expected.is_null() {
                    0
                } else {
                    expected
                        .as_u64()
                        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
                        .ok_or(BAD)?
                };
                compare(
                    width,
                    observed(
                        raw,
                        &["display_resolution", "displayResolution"],
                        resolution,
                    ),
                )
            }
            "collectionExternalIds" => {
                for id in expected.as_array().ok_or(BAD)? {
                    gallery_id(id.as_str().ok_or(BAD)?)?;
                }
                State::Unknown
            }
            _ => {
                let keys = display::FLAGS
                    .iter()
                    .find(|(k, _)| *k == field)
                    .ok_or(BAD)?
                    .1;
                compare(
                    expected.as_bool().ok_or(BAD)?,
                    observed(raw, keys, display::flag),
                )
            }
        };
        results.push(Check { field, state });
    }
    Ok(results)
}

fn gallery_id(id: &str) -> Result<String, &'static str> {
    if id.is_empty()
        || trim(id) != id
        || id.encode_utf16().count() > 200
        || id.chars().any(char::is_control)
    {
        return Err("Choose a valid gallery identifier.");
    }
    Ok(id.to_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GalleryCheck {
    pub id: String,
    pub expected: bool,
    pub found: Option<bool>,
    pub state: State,
}

/// Check additions and removals together. Supply a negative observation
/// only after exhausting the gallery pages. Conflicting observations
/// for one gallery need a fresh read. Preserve the original identifier.
pub fn galleries(
    previous: &[String],
    desired: &[String],
    observations: &[(String, bool)],
) -> Result<Vec<GalleryCheck>, &'static str> {
    let mut selected = BTreeMap::new();
    for id in previous.iter().chain(desired) {
        selected.entry(gallery_id(id)?).or_insert(id);
    }
    let wanted = desired
        .iter()
        .map(|id| gallery_id(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let mut seen = BTreeMap::new();
    for (id, found) in observations {
        let key = gallery_id(id)?;
        if !selected.contains_key(&key) {
            return Err("Unexpected gallery observation.");
        }
        let entry = seen.entry(key).or_insert(Some(*found));
        if *entry != Some(*found) {
            *entry = None;
        }
    }
    let mut checks = vec![];
    for (key, id) in selected {
        let expected = wanted.contains(&key);
        let found = seen.get(&key).copied().flatten();
        checks.push(GalleryCheck {
            id: id.clone(),
            expected,
            found,
            state: compare(expected, found),
        });
    }
    Ok(checks)
}

/// Merge only coherent, recognized provider settings. Pass an empty object
/// as the prior value to project a fresh settings snapshot. An absent or
/// contradictory observation makes no change to the previous settings.
/// Never use a merged snapshot as evidence of what was observed now.
pub fn merge_settings(prior: &Value, raw: &Value) -> Result<Value, &'static str> {
    if !prior.is_object() || !raw.is_object() {
        return Err("Expected metadata objects.");
    }
    let mut result = prior.clone();
    let mut replace = |aliases: &[&str], value: Value| {
        // Clear shadowing historical spellings only for this observed setting.
        for alias in aliases {
            if let Some(fields) = result.as_object_mut() {
                fields.remove(*alias);
            }
            if let Some(fields) = result.get_mut("submission").and_then(Value::as_object_mut) {
                fields.remove(*alias);
            }
        }
        result[aliases[0]] = value;
    };
    for &(_, keys) in display::FLAGS {
        if let Some(flag) = observed(raw, keys, display::flag) {
            replace(keys, flag.into());
        }
    }
    let level = &["mature_level", "matureLevel"];
    if let Some(s) = observed(raw, level, |v| match trim(v.as_str()?) {
        s @ ("moderate" | "strict") => Some(s.to_owned()),
        _ => None,
    }) {
        replace(level, s.into());
    }
    let labels = &["mature_classification", "matureClassification"];
    if let Some(values) = observed(raw, labels, classifications)
        && values.iter().all(|s| {
            matches!(
                s.as_str(),
                "nudity" | "sexual" | "gore" | "language" | "ideology"
            )
        })
    {
        replace(
            labels,
            Value::Array(values.into_iter().map(Value::String).collect()),
        );
    }
    let width = &["display_resolution", "displayResolution"];
    if let Some(pixels) = observed(raw, width, resolution) {
        replace(width, pixels.into());
    }
    Ok(result)
}
