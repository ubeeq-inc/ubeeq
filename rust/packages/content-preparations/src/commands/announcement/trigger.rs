//! Freeze a stable destination selection in the order chosen by the author.
use super::{Failure, HashSet, Result, Value, error, json, list, text, unavailable};

pub(super) fn default_template() -> Value {
    json!({"blocks":[{"id":"announcement-text","type":"paragraph","text":"Now available: {{collection.title}} — {{primaryLink.url}}"}]})
}
pub(super) fn template(announce: &Value) -> Value {
    announce
        .get("template")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(default_template)
}

fn rebind() -> Failure {
    error(
        409,
        "destination_unavailable",
        "Rebind the unavailable announcement destinations.",
    )
}

pub(in crate::commands) fn selected<'a>(
    announce: &Value,
    options: &'a [Value],
) -> Result<Vec<&'a Value>> {
    let ids = list(&announce["destinationIds"])?;
    let mut remaining = HashSet::new();
    for id in ids {
        if !remaining.insert(text(id)?) {
            return Err(rebind());
        }
    }
    let mut found = Vec::new();
    for option in options {
        let id = text(&option["communityDestinationId"])?;
        if !ids.iter().any(|v| v == id) {
            continue;
        }
        if option["available"] != true
            || !remaining.remove(id)
            || !option["binding"]["provider"].is_string()
            || !option["destinationKey"].is_string()
            || !option["displayName"].is_string()
        {
            return Err(rebind());
        }
        found.push(option);
    }
    if !remaining.is_empty() {
        return Err(rebind());
    }
    Ok(found)
}

fn bind(announce: &Value, options: &[Value]) -> Result<Vec<Value>> {
    let available = selected(announce, options)?;
    list(&announce["destinationIds"])?
        .iter()
        .map(|id| {
            let dest = available
                .iter()
                .find(|o| &o["communityDestinationId"] == id)
                .ok_or_else(rebind)?;
            Ok(json!({"binding":dest["binding"],"settings":{"destinationId":id}}))
        })
        .collect()
}

fn default_for(v: &Value, key: &str, otherwise: Value) -> Value {
    v.get(key)
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(otherwise)
}

pub(in crate::commands) fn draft(announce: &Value, options: &[Value]) -> Result<Value> {
    let selected = bind(announce, options)?;
    let template = template(announce);
    let timing = default_for(
        announce,
        "timing",
        if announce["delayMs"].as_u64().unwrap_or_default() > 0 {
            json!({"mode":"delay_after_publication","durationMs":announce["delayMs"],"timeZone":"Etc/UTC"})
        } else {
            json!({"mode":"after_publication","timeZone":"Etc/UTC"})
        },
    );
    let late = default_for(
        announce,
        "latePolicy",
        json!({"mode":"hold","maximumLatenessMs":86400000}),
    );
    let links = default_for(
        announce,
        "links",
        json!({"primary":{"destinationKey":"native","label":"View content"},"secondary":[]}),
    );
    let media = default_for(announce, "media", json!({"mode":"none"}));
    let mut value = json!({"behaviour":if selected.is_empty(){"off"}else{"draft"},"template":template,
        "destinations":selected,"media":media,"links":links,"completion":{"mode":"all_required"},
        "timing":timing,"latePolicy":late});
    if let Some(f) = announce.get("followUp").filter(|v| !v.is_null()) {
        if !f.is_object() {
            return Err(unavailable());
        }
        value["followUp"] = json!({"enabled":true,"template":default_for(f,"template",template),
            "destinations":bind(f,options)?,"media":f["media"],"timing":f["timing"],"latePolicy":f["latePolicy"]});
    } else if announce["followUpDelayMs"].as_u64().unwrap_or_default() > 0 {
        value["followUp"] = json!({"enabled":true,"template":template,"destinations":selected,
            "media":{"mode":"none"},"timing":{"mode":"delay_after_parent","durationMs":announce["followUpDelayMs"],
            "anchor":{"mode":"corresponding_destination"},"timeZone":"Etc/UTC"},"latePolicy":late});
    }
    Ok(value)
}
