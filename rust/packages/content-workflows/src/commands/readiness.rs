use super::*;

/// ECMAScript WhiteSpace and LineTerminator. In particular U+0085 is
/// ordinary name text, and a byte order mark at either end is whitespace.
pub(super) fn trim(s: &str) -> &str {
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

/// Check all intake and setting blockers before creating a save operation.
pub(super) fn ready(row: &Value) -> Result<bool> {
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
