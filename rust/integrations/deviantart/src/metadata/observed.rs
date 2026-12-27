//! Compare explicit desired fields with the last authorized observations.
//! The caller verifies account, publication and tenant binding before entry.
use super::{Error, Value, description, plain_text, title, trim};
use std::collections::BTreeSet;

/// A missing observation cannot establish that a write is needed or safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    Matches,
    Differs,
    Unknown,
}

fn labels(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .chain(value.as_object().into_iter().flat_map(|m| m.values()))
        .filter_map(Value::as_str)
        .map(|s| trim(s).to_lowercase())
        .collect()
}

fn width(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| trim(value.as_str()?).parse().ok())
        .filter(|n| n.is_finite() && *n > 0.)
}

fn submitted(raw: &Value) -> bool {
    raw["status"] == "success"
        && ["itemid", "stash_itemid"].iter().any(|k| {
            raw[*k].as_str().is_some_and(|s| !s.is_empty())
                || raw[*k].as_u64().is_some_and(|n| n > 0)
        })
}

fn setting(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        "displayResolution" => ("display_resolution", Value::Null),
        "allowFreeDownload" => ("allow_free_download", Value::Bool(false)),
        "addWatermark" => ("add_watermark", Value::Bool(false)),
        "allowComments" => ("allow_comments", Value::Bool(true)),
        "isMature" => ("is_mature", Value::Bool(false)),
        "matureLevel" => ("mature_level", Value::String("moderate".into())),
        "matureClassification" => ("mature_classification", Value::Array(vec![])),
        "isAiGenerated" => ("is_ai_generated", Value::Bool(false)),
        "noAi" => ("noai", Value::Bool(false)),
        _ => return None,
    })
}

struct Evidence<'a> {
    provider: &'a Value,
    remote: &'a Value,
    legacy: Option<&'a Value>,
}

impl Evidence<'_> {
    fn read(&self, name: &str) -> Option<Value> {
        let external = match name {
            "title" => "externalTitle",
            "description" => "externalDescription",
            "tags" => "externalTags",
            _ => {
                let (key, default) = setting(name)?;
                let data = self
                    .legacy
                    .and_then(|v| v.get("rawMetadataJson"))
                    .filter(|v| !v.is_null())
                    .unwrap_or(self.provider);
                return data
                    .get(key)
                    .cloned()
                    .or_else(|| submitted(data).then_some(default));
            }
        };
        self.remote
            .get(name)
            .filter(|v| !v.is_null())
            .or_else(|| self.legacy?.get(external))
            .cloned()
    }

    fn same(&self, name: &str, want: &Value, got: &Value) -> Result<bool, Error> {
        fn text(v: &Value) -> Result<&str, Error> {
            v.as_str().ok_or(Error::InvalidWork)
        }
        Ok(match name {
            "title" => title(text(want)?) == title(text(got)?),
            "description" => {
                let normalize = if self.provider["deviantArtDescriptionFormat"] == "plain_text_v1" {
                    plain_text
                } else {
                    description
                };
                let render = |v: &Value| {
                    if v.is_null() {
                        normalize("")
                    } else {
                        normalize(text(v)?)
                    }
                };
                render(want)? == render(got)?
            }
            "displayResolution" => width(want) == width(got),
            "tags" => {
                let omitted: BTreeSet<_> = self.provider["deviantArtOmittedTags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_lowercase)
                    .collect();
                labels(want)
                    .difference(&omitted)
                    .eq(labels(got).difference(&omitted))
            }
            "matureClassification" => labels(want) == labels(got),
            _ => want == got,
        })
    }
}

/// Consult reconciled text and tags first, then the bound external record.
/// Only an identified successful submission supplies omitted option defaults.
/// Local edits, staged overrides and pending jobs are never observations.
pub fn compare(
    publication: &Value,
    desired: &Value,
    legacy: Option<&Value>,
) -> Result<Observation, Error> {
    use Observation::*;
    if publication["destination"] != "deviantart"
        || publication["status"] != "live"
        || legacy.is_some_and(|row| row["syncStatus"] != "active")
    {
        return Ok(Unknown);
    }
    let fields = desired.as_object().ok_or(Error::InvalidWork)?;
    if fields.is_empty() {
        return Ok(Unknown);
    }
    let evidence = Evidence {
        provider: &publication["providerData"],
        remote: &publication["sync"]["reconciliation"]["remote"],
        legacy,
    };
    let mut result = Matches;
    for (field, want) in fields {
        if matches!(field.as_str(), "matureLevel" | "matureClassification")
            && desired["isMature"] == false
        {
            continue;
        }
        let Some(got) = evidence.read(field) else {
            result = Unknown;
            continue;
        };
        if !evidence.same(field, want, &got)? {
            return Ok(Differs);
        }
    }
    Ok(result)
}

/// Map a caller-approved content snapshot to its comparable form. This is
/// for field diffs, distinct from determining whether a submission succeeded.
/// Preserve the raw observations separately for a later user decision.
pub fn comparable(publication: &Value, content: &Value) -> Result<Value, Error> {
    let mut snapshot = content.as_object().ok_or(Error::InvalidWork)?.clone();
    let data = &publication["providerData"];
    if let Some(tags) = snapshot.get_mut("tags").and_then(Value::as_array_mut) {
        let omitted = data["deviantArtOmittedTags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| trim(s).to_lowercase())
            .collect::<BTreeSet<_>>();
        tags.retain(|tag| {
            tag.as_str()
                .is_none_or(|v| !omitted.contains(&trim(v).to_lowercase()))
        });
    }
    if let Some(Value::String(value)) = snapshot.get_mut("title") {
        *value = title(value)
    }
    if let Some(Value::String(value)) = snapshot.get_mut("description") {
        *value = if data["deviantArtDescriptionFormat"] == "plain_text_v1" {
            plain_text(value)?
        } else {
            description(value)?
        };
    }
    Ok(Value::Object(snapshot))
}
