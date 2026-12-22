//! Recheck persisted draft invariants before saving. Inputs are existing
//! admitted records, never arbitrary object, template or setup patches.
use super::*;
use std::collections::BTreeSet;
mod settings;

fn string(value: &Value, min: usize, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| (min..=max).contains(&s.encode_utf16().count()))
}
fn choice(value: &Value, list: &str) -> bool {
    value
        .as_str()
        .is_some_and(|s| list.split_ascii_whitespace().any(|word| word == s))
}
fn optional(value: &Value, field: &str, min: usize, max: usize) -> bool {
    value.get(field).is_none_or(|v| string(v, min, max))
}
fn list(value: &Value, count: usize, min: usize, max: usize) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.len() <= count && a.iter().all(|v| string(v, min, max)))
}
fn objects(rows: &Value) -> Result<()> {
    let items = rows
        .as_array()
        .filter(|a| a.len() <= 250)
        .ok_or_else(|| invalid("Choose up to 250 intake objects."))?;
    let ids = items
        .iter()
        .map(|o| o["id"].as_str())
        .collect::<BTreeSet<_>>();
    if ids.len() != items.len() {
        return Err(invalid("Intake object identities must be distinct."));
    }
    for o in items {
        if !o["existingCollection"].is_null()
            && (o["existingCollection"]["kind"] != "collection"
                || o["provenance"] != "existing"
                || !choice(&o["role"], "original excluded"))
        {
            return Err(invalid(
                "A referenced Collection must remain a child grouping or be excluded.",
            ));
        }
        if !string(&o["id"], 1, 200)
            || !string(&o["operationId"], 1, 200)
            || !string(&o["filename"], 0, 255)
            || !choice(
                &o["media"],
                "image gallery video audio literature article animation mixed",
            )
            || !choice(&o["role"], "original preview cover attachment excluded")
            || !choice(&o["state"], "pending processing ready failed reference")
            || !choice(
                &o["provenance"],
                "uploaded_original uploaded_prepared existing authored external_reference",
            )
            || !list(&o["targets"], 250, 1, 200)
            || !optional(o, "text", 0, 100_000)
            || !optional(o, "title", 0, 300)
        {
            return Err(invalid("Invalid intake object."));
        }
        if o["role"] == "preview"
            && o["targets"].as_array().is_some_and(|a| {
                a.iter().any(|id| {
                    items
                        .iter()
                        .any(|v| v["id"] == *id && v["role"] != "original")
                })
            })
        {
            return Err(invalid(
                "A preview must target original content, not another supporting file.",
            ));
        }
        if o.get("body").is_some_and(|b| !b.is_array()) {
            return Err(damaged());
        }
    }
    Ok(())
}

pub(super) fn draft_settings(value: &Value) -> Result<()> {
    settings::validate(value)
}

pub(super) fn validate(row: &Value) -> Result<()> {
    objects(&row["objects"])?;
    draft_settings(&row["settings"])
}

pub(super) fn preset(settings: &Value) -> Result<()> {
    settings::validate(settings)?;
    let initial = &settings["announce"];
    for media in [&initial["media"], &initial["followUp"]["media"]] {
        if media["mode"] == "managed_previews"
            && media["assets"].as_array().is_some_and(Vec::is_empty)
        {
            return Err(invalid(
                "Select a bounded set of distinct managed preview assets.",
            ));
        }
    }
    Ok(())
}
