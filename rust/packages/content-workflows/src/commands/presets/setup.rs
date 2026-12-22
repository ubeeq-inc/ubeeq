use super::*;
use crate::commands::readiness::{self, trim};

/// A preset also needs at least one saved content unit.
pub(super) fn ready(row: &Value) -> Result<bool> {
    if row["units"].as_array().is_none_or(Vec::is_empty) {
        return Ok(false);
    }
    readiness::ready(row)
}

pub(super) fn metadata(source: &Value) -> Result<Value> {
    let profile = &source["profile"];
    let mut overrides: Vec<Value> = profile["overrides"]
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .filter(|r| r["publicationId"].is_null() || r["publicationId"] == "")
        .cloned()
        .collect();
    if let Some(publications) = source.get("publicationSettings") {
        for row in publications.as_array().ok_or_else(damaged)? {
            let mut mapped = json!({"destination":row["destination"],"values":row["values"]});
            for (from, to) in [("accountId", "accountId"), ("galleries", "targetIds")] {
                if let Some(v) = row.get(from) {
                    mapped[to] = v.clone()
                }
            }
            overrides.push(mapped)
        }
    }
    Ok(json!({"shared":profile["shared"],"overrides":overrides}))
}

pub(super) fn reusable(row: &Value) -> Result<Value> {
    let a = &row["applicability"];
    let name = row["name"].as_str().unwrap_or_default();
    if trim(name).is_empty()
        || name.encode_utf16().count() > 80
        || !matches!(
            a["arrangement"].as_str(),
            Some("work" | "collection" | "separate_works")
        )
        || !matches!(
            a["media"].as_str(),
            Some(
                "any"
                    | "image"
                    | "gallery"
                    | "video"
                    | "audio"
                    | "literature"
                    | "article"
                    | "animation"
                    | "mixed"
            )
        )
        || a.get("previewOrigin").is_some_and(|v| {
            !matches!(
                v.as_str(),
                Some(
                    "uploaded_original"
                        | "uploaded_prepared"
                        | "existing"
                        | "authored"
                        | "external_reference"
                )
            )
        })
    {
        return Err(invalid("Choose a valid preset name and applicability."));
    }
    if a.get("collectionType").is_some_and(|v| {
        a["arrangement"] != "collection"
            || !matches!(
                v.as_str(),
                Some("collection" | "gallery" | "series" | "playlist" | "volume")
            )
    }) {
        return Err(invalid(
            "Choose a supported grouping shape for this preset.",
        ));
    }
    validation::preset(&row["settings"])?;
    let mut p = preset(row)?;
    p["name"] = json!(trim(name));
    announcement::reusable(&mut p["settings"]["announce"])?;
    Ok(p)
}
