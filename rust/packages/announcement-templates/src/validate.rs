use super::*;
fn require(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or(InvalidInput)
}
fn literal(s: &str) -> bool {
    !s.contains("{{") && !s.contains("}}")
}
/// Validate substitutions without requiring values or rendering the text.
pub fn variables(s: &str) -> Result<()> {
    for cap in VAR.captures_iter(s) {
        require(
            COUNTS.contains(&&cap[1])
                || matches!(
                    &cap[1],
                    "collection.title"
                        | "collection.description"
                        | "creator.name"
                        | "release.kind"
                        | "release.publishedAt"
                        | "primaryLink.url"
                        | "primaryLink.label"
                        | "series.name"
                        | "release.label"
                ),
        )?;
    }
    require(literal(&VAR.replace_all(s, "")))
}
fn stable(id: &str, max: usize) -> bool {
    !id.is_empty()
        && id.len() <= max
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn group(b: &Value, g: &Value) -> Result<()> {
    require(b["type"] == "paragraph" && stable(text(&b["id"])?, 48))?;
    let heading = text(&g["heading"])?;
    let links = list(&g["links"])?;
    require(len(heading) <= 200 && links.len() <= 20)?;
    variables(heading)?;
    let mut ids = HashSet::new();
    for l in links {
        let id = text(&l["id"])?;
        let label = text(&l["label"])?;
        require(ids.insert(id) && stable(id, 24) && !label.trim().is_empty() && len(label) <= 300)?;
        variables(label)?;
        if let Some(unit) = l.get("countUnit") {
            require(len(text(unit)?) <= 80)?;
            variables(text(unit)?)?;
        }
        for k in ["required", "showCount"] {
            require(l.get(k).is_none_or(Value::is_boolean))?;
        }
        if let Some(v) = l.get("appearance") {
            require(matches!(text(v)?, "url" | "label" | "native"))?;
        }
        let s = &l["source"];
        match text(&s["kind"])? {
            "url" => require(l["showCount"] != true && durable_url(text(&s["url"])?))?,
            "publication" => {
                require((1..=512).contains(&len(text(&s["destinationKey"])?)))?;
                if let Some(c) = s.get("collectionId") {
                    require((1..=200).contains(&len(text(c)?)))?;
                }
            }
            "primary" => (),
            _ => return Err(InvalidInput),
        }
    }
    Ok(())
}
pub(super) fn reserve(items: &[Value], ids: &mut HashSet<String>, depth: u8) -> Result<()> {
    require(depth <= 16)?;
    for b in items {
        let id = text(&b["id"])?;
        require(!id.trim().is_empty() && ids.insert(id.to_owned()))?;
        if let Some(level) = b.get("level") {
            require(level.as_f64().is_some_and(|n| n >= 1.0 && n.fract() == 0.0))?;
        }
        if let Some(children) = b.get("children") {
            reserve(list(children)?, ids, depth + 1)?;
        }
    }
    Ok(())
}
fn validate_fields(items: &[Value]) -> Result<()> {
    for b in items {
        for (key, v) in b.as_object().ok_or(InvalidInput)? {
            match key.as_str() {
                "children" => validate_fields(list(v)?)?,
                "linkGroup" => group(b, v)?,
                "url" => {
                    let url = text(v)?;
                    require(url == "{{primaryLink.url}}" || (literal(url) && durable_url(url)))?;
                }
                k if FIELDS.contains(&k) && v.is_string() => variables(text(v)?)?,
                k if ARRAYS.contains(&k) => {
                    for item in list(v)? {
                        variables(text(item)?)?;
                    }
                }
                _ => require(literal(&v.to_string()))?,
            }
        }
    }
    Ok(())
}
fn blocks(items: &[Value]) -> Result<()> {
    reserve(items, &mut HashSet::new(), 0)?;
    validate_fields(items)
}
fn presentation(v: &Value) -> Result<()> {
    if let Some(p) = v.get("presentation") {
        require(
            p.is_object()
                && p.get("discord")
                    .is_none_or(|v| v == "message" || v == "embed")
                && p.get("title")
                    .is_none_or(|v| v == "automatic" || v == "body"),
        )?;
    }
    Ok(())
}
/// Validate all layers, independent of which destination is selected.
pub fn template(t: &Value) -> Result<()> {
    require(serde_json::to_vec(t).map_err(|_| InvalidInput)?.len() <= 200000)?;
    blocks(list(&t["blocks"])?)?;
    if let Some(overrides) = t.get("destinationOverrides") {
        for b in overrides.as_object().ok_or(InvalidInput)?.values() {
            blocks(list(b)?)?;
        }
    }
    for key in ["seriesName", "eventLabel"] {
        if let Some(v) = t["fields"].get(key) {
            let s = text(v)?;
            require(len(s) <= 200 && !s.contains(['\n', '\r']) && literal(s))?;
        }
    }
    presentation(t)?;
    for name in ["platformCustomizations", "destinationCustomizations"] {
        let Some(map) = t.get(name) else { continue };
        let map = map.as_object().ok_or(InvalidInput)?;
        require(map.len() <= 100)?;
        for patch in map.values() {
            require(patch.is_object())?;
            presentation(patch)?;
            if let Some(edits) = patch.get("blockOverrides") {
                let edits = edits.as_object().ok_or(InvalidInput)?;
                require(
                    edits.len() <= 100 && edits.iter().all(|(id, b)| b.is_null() || b["id"] == *id),
                )?;
                blocks(
                    &edits
                        .values()
                        .filter(|b| !b.is_null())
                        .cloned()
                        .collect::<Vec<_>>(),
                )?;
            }
            if let Some(order) = patch.get("order") {
                let items = list(order)?;
                let mut seen = HashSet::new();
                require(
                    items.len() <= 100 && items.iter().all(|v| v.is_string() && seen.insert(v)),
                )?;
            }
        }
    }
    Ok(())
}
