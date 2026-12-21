use super::*;

/// ECMAScript WhiteSpace and LineTerminator. In particular U+0085 is
/// ordinary name text, and a byte order mark at either end is whitespace.
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn empty(value: &Value) -> bool {
    value.as_array().is_none_or(Vec::is_empty)
}

fn needs_media(message: &Value) -> bool {
    let media = &message["media"];
    if media["mode"] == "managed_previews" {
        empty(&media["assets"])
    } else {
        message["mediaRequirement"] == "select_managed_previews"
    }
}

/// Capture and replacement require a saved, unblocked content unit. Only
/// the decision is needed here; the editor reports individual blockers.
pub(super) fn ready(row: &Value) -> Result<bool> {
    if empty(&row["units"]) {
        return Ok(false);
    }
    validation::validate(row)?;
    let has_target = !row["entry"]["target"].is_null();
    let active = row["objects"]
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .filter(|o| o["role"] != "excluded");
    let originals = active.clone().filter(|o| o["role"] == "original").count();
    let settings = &row["settings"];
    if !has_target
        && (active.clone().next().is_none()
            || trim(row["title"].as_str().ok_or_else(damaged)?).is_empty())
    {
        return Ok(false);
    }
    if originals > 0
        && row["arrangementConfirmed"] != true
        && crate::intake::suggest(&row["entry"], &row["objects"])?.0["needsChoice"] == true
    {
        return Ok(false);
    }
    let mut preview = false;
    for object in active {
        if object["state"] != "ready" && object["state"] != "reference" {
            return Ok(false);
        }
        if !object["existingCollection"].is_null()
            && (row["arrangement"] != "collection"
                || settings["structure"]["collectionType"] != "volume")
        {
            return Ok(false);
        }
        if object["role"] == "preview" {
            if !has_target && empty(&object["targets"]) {
                return Ok(false);
            }
            preview = true;
        }
        if originals > 1
            && (object["role"] == "cover" || object["role"] == "attachment")
            && empty(&object["targets"])
        {
            return Ok(false);
        }
    }
    if settings["preview"] == "uploaded" && !preview && empty(&row["previews"]) {
        return Ok(false);
    }
    let initial = &settings["announce"];
    Ok(initial["mode"] == "off" || (!needs_media(initial) && !needs_media(&initial["followUp"])))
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
