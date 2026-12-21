//! Turn already admitted announcement settings into reusable choices.
//! Project nested overrides too. A concrete link or asset is an error,
//! even if it only appears in one destination's customization.
use super::*;

fn choose(value: &Value, keys: &str) -> Result<Value> {
    if !value.is_object() {
        return Err(damaged());
    }
    let mut result = json!({});
    for key in keys.split_ascii_whitespace() {
        if let Some(v) = value.get(key) {
            if v.is_array() || v.is_object() {
                return Err(damaged());
            }
            result[key] = v.clone();
        }
    }
    Ok(result)
}
fn array(value: &Value, project: impl Fn(&Value) -> Result<Value>) -> Result<Value> {
    value
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .map(project)
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
}
fn map(value: &Value, project: impl Fn(&str, &Value) -> Result<Value>) -> Result<Value> {
    let mut out = json!({});
    for (key, child) in value
        .as_object()
        .filter(|v| v.len() <= 100)
        .ok_or_else(damaged)?
    {
        out[key] = project(key, child)?
    }
    Ok(out)
}
fn text(v: &Value) -> Result<Value> {
    v.as_str().map(Value::from).ok_or_else(damaged)
}
fn url(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        let lower = s.to_ascii_lowercase();
        lower.contains("https://") || lower.contains("http://")
    })
}

fn link(v: &Value) -> Result<Value> {
    let mut result = choose(v, "id label appearance required showCount countUnit")?;
    let source = &v["source"];
    result["source"] = match source["kind"].as_str() {
        Some("primary") => json!({"kind":"primary"}),
        Some("publication") if source["collectionId"].is_null() => {
            choose(source, "kind destinationKey")?
        }
        Some("url" | "publication") => {
            return Err(invalid(
                "Use links to the current subject instead of specific URLs or Collections in this preset.",
            ));
        }
        _ => return Err(damaged()),
    };
    Ok(result)
}

fn block(v: &Value) -> Result<Value> {
    if ["assetId", "fileId", "url", "html", "data"]
        .iter()
        .any(|k| !v[k].is_null() && v[k] != "")
        || v.get("children")
            .is_some_and(|a| !a.as_array().is_some_and(Vec::is_empty))
    {
        return Err(invalid(
            "Replace content-specific media, links and embedded content with reusable subject variables before saving this preset.",
        ));
    }
    if !v["id"].is_string() || !v["type"].is_string() {
        return Err(damaged());
    }
    let mut result = choose(
        v,
        "id type text level caption quote author title label alt question groupId linkAppearance",
    )?;
    for key in ["items", "answers"] {
        if let Some(list) = v.get(key) {
            result[key] = array(list, text)?
        }
    }
    if let Some(group) = v.get("linkGroup") {
        let mut links = choose(group, "heading")?;
        links["links"] = array(&group["links"], link)?;
        result["linkGroup"] = links;
    }
    if ["text", "quote", "caption", "title"]
        .iter()
        .any(|k| url(&v[k]))
    {
        return Err(invalid(
            "Use a subject link variable instead of a specific URL in this preset.",
        ));
    }
    Ok(result)
}

fn presentation(v: &Value) -> Result<Value> {
    if v.get("discord")
        .is_some_and(|f| f != "message" && f != "embed")
        || v.get("title")
            .is_some_and(|f| f != "automatic" && f != "body")
    {
        return Err(damaged());
    }
    choose(v, "discord title")
}
fn customization(_: &str, v: &Value) -> Result<Value> {
    if !v.is_object() {
        return Err(damaged());
    }
    let mut output = json!({});
    if let Some(order) = v.get("order") {
        let list = order
            .as_array()
            .filter(|a| a.len() <= 100)
            .ok_or_else(damaged)?;
        if list
            .iter()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>()
            .len()
            != list.len()
        {
            return Err(damaged());
        }
        output["order"] = array(order, text)?
    }
    if let Some(p) = v.get("presentation") {
        output["presentation"] = presentation(p)?
    }
    if let Some(bs) = v.get("blockOverrides") {
        output["blockOverrides"] = map(bs, |id, b| {
            if b.is_null() {
                Ok(Value::Null)
            } else if b["id"] == id {
                block(b)
            } else {
                Err(damaged())
            }
        })?
    }
    Ok(output)
}
fn template(v: &Value) -> Result<Value> {
    let mut result = json!({});
    if let Some(fields) = v.get("fields") {
        for key in ["seriesName", "eventLabel"] {
            if url(&fields[key]) {
                return Err(invalid(
                    "Use reusable branding or event labels instead of concrete URLs in preset fields.",
                ));
            }
        }
        result["fields"] = choose(fields, "seriesName eventLabel")?;
    }
    result["blocks"] = array(&v["blocks"], block)?;
    if let Some(p) = v.get("presentation") {
        result["presentation"] = presentation(p)?
    }
    for key in ["platformCustomizations", "destinationCustomizations"] {
        if let Some(c) = v.get(key) {
            result[key] = map(c, customization)?
        }
    }
    if let Some(d) = v.get("destinationOverrides") {
        result["destinationOverrides"] = map(d, |_, bs| array(bs, block))?
    }
    Ok(result)
}

fn project(message: &mut Value) -> Result<()> {
    if let Some(value) = message.get("template") {
        message["template"] = template(value)?
    }
    if let Some(media) = message.get("media") {
        match media["mode"].as_str() {
            Some("cover") => message["media"] = choose(media, "mode caption altText")?,
            Some("none") => message["media"] = json!({"mode":"none"}),
            Some("managed_previews") => {
                message["mediaRequirement"] = json!("select_managed_previews");
                message["media"] = json!({"mode":"none"});
            }
            _ => return Err(damaged()),
        }
    }
    Ok(())
}

fn zone(timing: &Value) -> Result<Value> {
    let time = if timing["mode"] == "at_time" {
        &timing["civilTime"]
    } else {
        timing
    };
    text(&time["timeZone"])
}

pub(super) fn reusable(initial: &mut Value) -> Result<()> {
    project(initial)?;
    if let Some(timing) = initial.get("timing") {
        initial["timing"] = match timing["mode"].as_str() {
            Some("delay_after_publication") => choose(timing, "mode durationMs timeZone")?,
            Some("after_publication" | "at_time") => {
                json!({"mode":"after_publication","timeZone":zone(timing)?})
            }
            _ => return Err(damaged()),
        };
    }
    let delay = initial["followUpDelayMs"].as_u64().unwrap_or(86_400_000);
    if let Some(follow) = initial.get_mut("followUp") {
        project(follow)?;
        let timing = &follow["timing"];
        let duration = match timing["mode"].as_str() {
            Some("at_time") => delay,
            Some("delay_after_parent") => timing["durationMs"].as_u64().ok_or_else(damaged)?,
            _ => return Err(damaged()),
        };
        let anchor = &timing["anchor"];
        let keys = if anchor["mode"] == "parent_destination" {
            "mode destinationKey"
        } else {
            "mode"
        };
        follow["timing"] = json!({"mode":"delay_after_parent","durationMs":duration,"timeZone":zone(timing)?,"anchor":choose(anchor,keys)?});
    }
    Ok(())
}
