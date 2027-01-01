//! Pure metadata normalizers. A saved preference is separate from a
//! reviewed edit. Authority, omission policy and persistence belong to the host.
use crate::{trim, whitespace};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::LazyLock};

static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_]{1,64}$").expect("static tag pattern"));

/// Merge without changing the spelling or order of prior tags.
pub fn merge_tags(existing: &[String], defaults: &[String]) -> Result<Vec<String>, &'static str> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for tag in existing.iter().chain(defaults) {
        if seen.insert(tag.to_lowercase()) {
            if result.len() >= 30 {
                return Err(
                    "Adding these defaults would exceed 30 tags. Reduce the defaults or edit this Work’s tags first.",
                );
            }
            result.push(tag.clone());
        }
    }
    Ok(result)
}

/// Validate submitted tags before they are stored as preferences. The
/// input count is bounded before trimming, removing blanks or deduplicating.
pub fn normalize_tags(input: &Value) -> Result<Vec<String>, &'static str> {
    let message = "Enter up to 30 tags.";
    let tags = input.as_array().filter(|v| v.len() <= 30).ok_or(message)?;
    let mut joined = Vec::with_capacity(tags.len());
    for item in tags {
        let tag = item
            .as_str()
            .ok_or(message)?
            .split(whitespace)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        if !tag.is_empty() {
            joined.push(tag);
        }
    }
    let tags = merge_tags(&[], &joined)?;
    if !tags.iter().all(|tag| TAG.is_match(tag)) {
        return Err("Tags may contain letters, numbers and underscores, up to 64 characters each.");
    }
    Ok(tags)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Omission {
    ReportedUnaccepted,
    RepeatedOmission,
}

/// Select compatibility omissions using evidence supplied for this account
/// only. Do not infer a provider-wide rule from missing or ambiguous reads.
pub fn tag_selection(tags: &[String], mut reason: impl FnMut(&str) -> Option<Omission>) -> Value {
    let mut seen = BTreeSet::new();
    let mut skipped = BTreeSet::new();
    let mut retained = Vec::new();
    let mut omissions = Vec::new();
    for tag in tags {
        let key = trim(tag).to_lowercase();
        if !key.is_empty()
            && seen.insert(key.clone())
            && let Some(code) = reason(&key)
        {
            omissions.push(json!({"tag":key,"reason":code}));
            skipped.insert(key.clone());
        }
        if !skipped.contains(&key) {
            retained.push(tag);
        }
    }
    json!({"tags":retained,"omissions":omissions})
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MatureLevel {
    #[default]
    Moderate,
    Strict,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Classification {
    Gore,
    Ideology,
    Language,
    Nudity,
    Sexual,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Labels {
    pub is_ai_generated: bool,
    pub no_ai: bool,
    pub is_mature: bool,
    pub mature_level: MatureLevel,
    pub mature_classification: BTreeSet<Classification>,
}

const BAD_LABELS: &str = "Choose valid AI and Mature labels.";
const KEYS: [(&str, &str); 5] = [
    ("isAiGenerated", "is_ai_generated"),
    ("noAi", "noai"),
    ("isMature", "is_mature"),
    ("matureLevel", "mature_level"),
    ("matureClassification", "mature_classification"),
];

impl Labels {
    /// Recover defaults from a partial preset, including inactive categories.
    pub fn from_preset(preset: Option<&Value>) -> Result<Self, &'static str> {
        let mut merged = json!(Self::default());
        if let Some(value) = preset {
            let map = value.as_object().ok_or(BAD_LABELS)?;
            for (key, _) in KEYS {
                if let Some(v) = map.get(key) {
                    merged[key] = v.clone();
                }
            }
        }
        Self::normalize(&merged, true)
    }

    /// A full edit requires an explicit choice for every label field.
    pub fn normalize(value: &Value, preserve_inactive: bool) -> Result<Self, &'static str> {
        if !value.is_object()
            || !value["matureLevel"].is_string()
            || !value["matureClassification"]
                .as_array()
                .is_some_and(|v| v.iter().all(Value::is_string))
        {
            return Err(BAD_LABELS);
        }
        let mut labels: Self = serde_json::from_value(value.clone()).map_err(|_| BAD_LABELS)?;
        if !preserve_inactive && !labels.is_mature {
            labels.mature_classification.clear();
        }
        Ok(labels)
    }

    /// Patch one named preference without applying other submitted fields.
    pub fn patch(&self, field: &str, values: &Value) -> Result<Self, &'static str> {
        if !KEYS.iter().any(|(key, _)| field == *key) {
            return Err("Choose a supported label default.");
        }
        let mut changed = json!(self);
        changed[field] = values.get(field).ok_or(BAD_LABELS)?.clone();
        Self::normalize(&changed, true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    #[serde(rename = "ai")]
    Ai,
    #[serde(rename = "mature")]
    Mature,
    #[serde(rename = "noai")]
    NoAi,
}

pub fn groups(input: &Value) -> Result<BTreeSet<Group>, &'static str> {
    let error = "Select at least one label to update.";
    if !input
        .as_array()
        .is_some_and(|v| v.iter().all(Value::is_string))
    {
        return Err(error);
    }
    let groups: BTreeSet<Group> = serde_json::from_value(input.clone()).map_err(|_| error)?;
    if groups.is_empty() {
        return Err(error);
    }
    Ok(groups)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Fill,
    Replace,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelChange {
    pub labels: Value,
    pub existing_labels: Value,
}

/// Compute just the selected differences. A stored false is an explicit
/// choice. The maturity switch and its dependent fields form one group.
pub fn label_change(
    defaults: &Labels,
    mode: Mode,
    groups: &BTreeSet<Group>,
    metadata: &Value,
    overrides: &Value,
) -> Result<LabelChange, &'static str> {
    if groups.is_empty() {
        return Err("Select at least one label to update.");
    }
    let read = |name: &str| {
        overrides
            .get(name)
            .or_else(|| metadata.get(name))
            .unwrap_or(&Value::Null)
    };
    let previous = |i: usize| {
        let (name, saved) = KEYS[i];
        match read(saved) {
            Value::Null => read(name),
            v => v,
        }
    };
    let source = json!(defaults);
    let mut labels = json!({});
    let mut existing_labels = json!({});
    for (group, keys) in [
        (Group::Ai, 0..1),
        (Group::NoAi, 1..2),
        (Group::Mature, 2..5),
    ] {
        if groups.contains(&group) && (mode == Mode::Replace || !previous(keys.start).is_boolean())
        {
            for i in keys {
                let key = KEYS[i].0;
                labels[key] = source[key].clone();
                // Never return arbitrary provider data in a review response.
                // A malformed value requires reconciliation before an edit.
                let old = previous(i);
                let valid = old.is_null()
                    || match i {
                        0..=2 => old.is_boolean(),
                        3 => matches!(old.as_str(), Some("moderate" | "strict")),
                        4 => old.as_array().is_some_and(|values| {
                            values.iter().all(|item| {
                                item.is_string()
                                    && serde_json::from_value::<Classification>(item.clone())
                                        .is_ok()
                            })
                        }),
                        _ => false,
                    };
                if !valid {
                    return Err("Review the saved label evidence before changing these settings.");
                }
                existing_labels[key] = old.clone();
            }
        }
    }
    Ok(LabelChange {
        labels,
        existing_labels,
    })
}
