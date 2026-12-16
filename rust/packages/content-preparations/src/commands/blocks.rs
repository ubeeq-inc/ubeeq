//! Preserve portable and stored block aliases using the bounded editor
//! profile. Inspect all input, including ignored blocks and metadata.
use super::{Editor, Error, Result, Value, error, json, scoped, validation};
use std::collections::BTreeSet;

const TYPES: &[&str] = &[
    "section",
    "heading",
    "paragraph",
    "image",
    "video",
    "audio",
    "quote",
    "divider",
    "embed",
    "file",
    "link",
    "credit",
    "grouping",
    "carousel",
    "pdf_preview",
    "html_fragment",
    "gallery_preview",
    "premium_promotion",
    "selected_portfolio",
    "gallery_list",
    "update_list",
    "page_link",
];
const FIELDS: &[(&str, usize)] = &[
    ("text", 20000),
    ("caption", 2000),
    ("quote", 4000),
    ("author", 200),
    ("url", 2048),
    ("mimeType", 255),
    ("title", 300),
    ("label", 300),
    ("html", 50000),
];

pub(super) fn bounded(s: &str, mut units: usize) -> &str {
    for (i, ch) in s.char_indices() {
        if ch.len_utf16() > units {
            return &s[..i];
        }
        units -= ch.len_utf16();
    }
    s
}
pub(super) fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
}
fn field<'a>(row: &'a Value, name: &str, fallback: &str) -> &'a Value {
    row.get(name)
        .filter(|v| !v.is_null())
        .unwrap_or(&row[fallback])
}
fn optional(field: &Value) -> Option<&str> {
    field.as_str().map(trim).filter(|s| !s.is_empty())
}

// Follow the same supported nodes and nullish aliases as the authored
// block parser, without projecting or truncating a saved body.
pub(super) fn references(body: &[Value]) -> BTreeSet<&str> {
    let mut assets = BTreeSet::new();
    let mut pending = body.iter().collect::<Vec<_>>();
    while let Some(row) = pending.pop() {
        if !optional(&row["type"]).is_some_and(|kind| TYPES.contains(&kind)) {
            continue;
        }
        if let Some(id) = optional(field(row, "mediaId", "assetId")) {
            assets.insert(id);
        }
        if let Some(children) = field(row, "blocks", "children").as_array() {
            pending.extend(children);
        }
    }
    assets
}

fn parse(
    input: &Value,
    parent: &str,
    references: &mut BTreeSet<String>,
    budget: &mut usize,
) -> Result<Value> {
    let mut out = vec![];
    if let Some(items) = input.as_array() {
        for (index, row) in items.iter().enumerate() {
            let Some(kind) = optional(&row["type"]).filter(|name| TYPES.contains(name)) else {
                continue;
            };
            let id = optional(field(row, "blockId", "id"))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{parent}{kind}-{}", index + 1));
            // Inherited paths may expand a short array into many long keys.
            *budget = budget.checked_sub(id.len()).ok_or_else(|| {
                super::invalid("This preparation is too large. Split it into smaller batches.")
            })?;
            let mut block = json!({"blockId":id,"type":kind});
            for &(name, budget) in FIELDS {
                if let Some(value) = row[name].as_str() {
                    block[name] = json!(bounded(value, budget));
                }
            }
            if let Some(n) = row["level"].as_f64() {
                block["level"] = json!(n.floor().clamp(1., 6.) as u8);
            }
            if let Some(asset) = optional(field(row, "mediaId", "assetId")) {
                block["mediaId"] = json!(asset);
                references.insert(asset.to_owned());
            }
            if let Some(file) = optional(&row["fileId"]) {
                block["fileId"] = json!(file);
            }
            let data = field(row, "payload", "data");
            if data.is_object() {
                block["payload"] = data.clone();
            }
            let children = field(row, "blocks", "children");
            if children.is_array() {
                block["blocks"] = parse(children, &format!("{id}/"), references, budget)?;
            }
            out.push(block);
        }
    }
    Ok(Value::Array(out))
}

pub(super) fn authored(view: &impl Editor, body: &Value) -> Result<Value> {
    validation::body(body)?;
    let mut references = BTreeSet::new();
    let blocks = parse(body, "", &mut references, &mut 180000)?;
    validation::body(&blocks)?;
    for id in references {
        if !view.asset(&id)?.is_some_and(|asset| {
            scoped(view, &asset) && asset["assetId"] == id && asset["deletedAt"].is_null()
        }) {
            return Err(error(
                400,
                "content_held",
                "Writing references an unavailable asset.",
            ));
        }
    }
    if serde_json::to_vec(&blocks)
        .map_err(|_| Error::InvalidInput)?
        .len()
        > 180000
    {
        return Err(super::invalid(
            "This preparation is too large. Split it into smaller batches.",
        ));
    }
    Ok(blocks)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_block_normalization_preserves_nested_identity_and_bounded_metadata() {
        let input = json!([false,{"type":" section ","children":[
            {"type":"heading","level":9,"text":"Heading","extra":false},
            {"type":"image","mediaId":" main ","assetId":"ignored","fileId":"other","payload":{"key":"v"}},
            {"type":"image","mediaId":"main","id":" manual "},
            {"type":"future","assetId":"ignored"}
        ]}]);
        let mut refs = BTreeSet::new();
        let result = parse(&input, "", &mut refs, &mut 180000).unwrap();
        assert_eq!(
            result,
            json!([{"type":"section","blockId":"section-2","blocks":[
                {"type":"heading","level":6,"text":"Heading","blockId":"section-2/heading-1"},
                {"type":"image","mediaId":"main","fileId":"other","payload":{"key":"v"},"blockId":"section-2/image-2"},
                {"type":"image","mediaId":"main","blockId":"manual"}
            ]}])
        );
        assert_eq!(refs, BTreeSet::from(["main".to_owned()]));
    }
    #[test]
    fn inherited_paths_have_a_finite_output_budget() {
        let rows = json!([{"type":"section","id":"a".repeat(300),"children":vec![json!({"type":"image"});601]}]);
        assert!(parse(&rows, "", &mut BTreeSet::new(), &mut 180000).is_err());
        assert_eq!(bounded("a🌿b", 3), "a🌿");
    }
}
