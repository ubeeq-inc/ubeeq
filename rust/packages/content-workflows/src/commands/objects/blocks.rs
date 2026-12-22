//! Stored editor blocks. Count ignored fields and unsupported subtrees
//! before normalizing, including metadata that will be copied verbatim.
use super::*;

const TYPES: &str = "section heading paragraph image video audio quote divider embed file link credit grouping carousel pdf_preview html_fragment gallery_preview premium_promotion selected_portfolio gallery_list update_list page_link";

pub(super) fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

// A split surrogate cannot be persisted as UTF-8. Reject that boundary.
pub(super) fn prefix(value: &str, mut remaining: usize) -> Result<&str> {
    for (index, ch) in value.char_indices() {
        if remaining == 0 {
            return Ok(&value[..index]);
        }
        remaining = remaining
            .checked_sub(ch.len_utf16())
            .ok_or_else(|| invalid("Invalid intake object."))?;
    }
    Ok(value)
}

fn bounds(value: &Value, depth: usize, remaining: &mut usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or_else(|| invalid("Content node budget exceeded."))?;
    if depth > 64 && (value.is_object() || value.is_array()) {
        return Err(invalid("Content nesting limit exceeded."));
    }
    match value {
        Value::Object(m) => {
            for v in m.values() {
                bounds(v, depth + 1, remaining)?
            }
        }
        Value::Array(a) => {
            for v in a {
                bounds(v, depth + 1, remaining)?
            }
        }
        _ => {}
    }
    Ok(())
}
pub(super) fn check(value: &Value) -> Result<()> {
    let mut budget = 10_000;
    bounds(value, 1, &mut budget)
}

fn either<'a>(row: &'a Value, first: &str, second: &str) -> &'a Value {
    row.get(first)
        .filter(|v| !v.is_null())
        .unwrap_or(&row[second])
}
fn name(v: &Value) -> Option<&str> {
    v.as_str().map(trim).filter(|s| !s.is_empty())
}

/// Collect identities from recognized editor blocks and media comparisons.
/// File IDs and external URLs never supply a canonical asset identity.
/// Includes only nested blocks reachable through a supported parent. The
/// host remains responsible for checking attachment and access evidence.
pub fn content_asset_references<'a>(
    body: &'a Value,
    media: &'a Value,
) -> std::result::Result<BTreeSet<&'a str>, crate::ReadError> {
    check(body).map_err(|_| crate::ReadError::InvalidRecord)?;
    let mut refs = BTreeSet::new();
    let mut stack = vec![body];
    while let Some(rows) = stack.pop() {
        for row in rows.as_array().into_iter().flatten() {
            if !name(&row["type"]).is_some_and(|t| TYPES.split_ascii_whitespace().any(|k| k == t)) {
                continue;
            }
            if let Some(id) = name(either(row, "mediaId", "assetId")) {
                refs.insert(id);
            }
            stack.push(either(row, "blocks", "children"));
        }
    }
    for row in media.as_array().into_iter().flatten() {
        let Some(id) = name(either(row, "mediaId", "assetId")) else {
            continue;
        };
        refs.insert(id);
        let item = either(&row["comparison"], "comparisonItem", "item");
        if let Some(id) = name(either(item, "mediaId", "assetId")) {
            refs.insert(id);
        }
    }
    Ok(refs)
}

fn normalize(
    input: &Value,
    parent: &str,
    assets: &mut BTreeSet<String>,
    remaining: &mut usize,
) -> Result<Value> {
    let mut out = Vec::new();
    for (offset, item) in input.as_array().into_iter().flatten().enumerate() {
        let Some(kind) =
            name(&item["type"]).filter(|t| TYPES.split_ascii_whitespace().any(|k| k == *t))
        else {
            continue;
        };
        let id = name(either(item, "blockId", "id"))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{parent}{kind}-{}", offset + 1));
        // Implicit child identities repeat their parent. Stop expansion
        // once the IDs alone cannot fit into the persisted draft.
        *remaining = remaining.checked_sub(id.len()).ok_or_else(too_large)?;
        let mut block = json!({"type":kind,"blockId":id});
        for (key, cap) in [
            ("text", 20000),
            ("caption", 2000),
            ("quote", 4000),
            ("author", 200),
            ("url", 2048),
            ("mimeType", 255),
            ("title", 300),
            ("label", 300),
            ("html", 50000),
        ] {
            if let Some(text) = item[key].as_str() {
                block[key] = json!(prefix(text, cap)?)
            }
        }
        if let Some(level) = item["level"].as_f64() {
            block["level"] = json!(level.floor().clamp(1., 6.) as u8)
        }
        if let Some(asset) = name(either(item, "mediaId", "assetId")) {
            assets.insert(asset.to_owned());
            block["mediaId"] = json!(asset);
        }
        if let Some(file) = name(&item["fileId"]) {
            block["fileId"] = json!(file)
        }
        let data = either(item, "payload", "data");
        if data.is_object() {
            block["payload"] = data.clone()
        }
        let children = either(item, "blocks", "children");
        if children.is_array() {
            block["blocks"] = normalize(children, &format!("{id}/"), assets, remaining)?;
        }
        out.push(block);
    }
    Ok(Value::Array(out))
}

pub(super) fn stored(value: &Value, assets: &mut BTreeSet<String>) -> Result<Value> {
    check(value)?;
    let mut budget = 180_000;
    let result = normalize(value, "", assets, &mut budget)?;
    // Asset extraction and draft validation both consume the normalized form.
    check(&result)?;
    Ok(result)
}
