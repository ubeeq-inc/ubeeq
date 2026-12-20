use super::{copy_text, either, identifier, object};
use serde_json::Value;
use std::fmt;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ContentBlockInputError {
    NodeBudget,
    Nesting,
    ExpandedIds,
}

impl ContentBlockInputError {
    pub fn code(self) -> &'static str {
        "invalid_content_structure"
    }
}

impl fmt::Display for ContentBlockInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NodeBudget => "Content node budget exceeded.",
            Self::Nesting => "Content nesting limit exceeded.",
            Self::ExpandedIds => "Generated block identifiers exceed the size limit.",
        })
    }
}

impl std::error::Error for ContentBlockInputError {}

type Result<T> = std::result::Result<T, ContentBlockInputError>;

// Count *all* input values, including unsupported rows and their data.
// Only containers count towards depth. No recursive descent past 64.
fn check(value: &Value, depth: u8, budget: &mut usize) -> Result<()> {
    *budget = budget
        .checked_sub(1)
        .ok_or(ContentBlockInputError::NodeBudget)?;
    if !value.is_object() && !value.is_array() {
        return Ok(());
    }
    if depth > 64 {
        return Err(ContentBlockInputError::Nesting);
    }
    match value {
        Value::Object(values) => {
            for item in values.values() {
                check(item, depth + 1, budget)?;
            }
        }
        Value::Array(values) => {
            for item in values {
                check(item, depth + 1, budget)?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn supported(kind: &str) -> bool {
    matches!(
        kind,
        "section"
            | "heading"
            | "paragraph"
            | "image"
            | "video"
            | "audio"
            | "quote"
            | "divider"
            | "embed"
            | "file"
            | "link"
            | "credit"
            | "grouping"
            | "carousel"
            | "pdf_preview"
            | "html_fragment"
            | "gallery_preview"
            | "premium_promotion"
            | "selected_portfolio"
            | "gallery_list"
            | "update_list"
            | "page_link"
    )
}

/// Convert editor blocks to the original stored field names. Missing and
/// non-array inputs yield an empty list. Unknown rows consume their input
/// positions, so generated IDs are stable when a row is skipped.
pub fn parse_stored_post_blocks(input: &Value) -> Result<Vec<Value>> {
    parse_checked(input, false)
}

/// Match the core editor's `unbounded` option for authored content. Keep
/// text, quote and HTML fields intact throughout the tree. Other display
/// fields and all structural limits still apply. Hosts must bound the input
/// size before parsing, and sanitize HTML before displaying it.
pub fn parse_authored_post_blocks(input: &Value) -> Result<Vec<Value>> {
    parse_checked(input, true)
}

fn parse_checked(input: &Value, preserve_text: bool) -> Result<Vec<Value>> {
    let mut nodes_left = 10_000;
    check(input, 1, &mut nodes_left)?;
    // A long supplied parent ID is copied into every generated child ID.
    // Bound this independent amplification before allocating each string.
    let mut generated_bytes = 10 * 1024 * 1024;
    parse(input, "", &mut generated_bytes, preserve_text)
}

fn parse(
    input: &Value,
    parent: &str,
    bytes_left: &mut usize,
    preserve_text: bool,
) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let Some(rows) = input.as_array() else {
        return Ok(out);
    };
    for (index, row) in rows.iter().enumerate() {
        let Some(kind) = identifier(&row["type"]).filter(|v| supported(v)) else {
            continue;
        };
        let id = match identifier(either(row, "blockId", "id")) {
            Some(supplied) => supplied.to_owned(),
            None => {
                let local = format!("{kind}-{}", index + 1);
                let separator = if parent.is_empty() { "" } else { "/" };
                *bytes_left = bytes_left
                    .checked_sub(parent.len() + separator.len() + local.len())
                    .ok_or(ContentBlockInputError::ExpandedIds)?;
                format!("{parent}{separator}{local}")
            }
        };
        let mut block = object();
        block["type"] = kind.into();
        for (key, limit) in [
            ("text", 20_000),
            ("caption", 2_000),
            ("quote", 4_000),
            ("author", 200),
            ("url", 2_048),
            ("mimeType", 255),
            ("title", 300),
            ("label", 300),
            ("html", 50_000),
        ] {
            if preserve_text && matches!(key, "text" | "quote" | "html") {
                if row[key].is_string() {
                    block[key] = row[key].clone();
                }
            } else {
                copy_text(&mut block, row, key, limit, false);
            }
        }
        if let Some(level) = row["level"].as_f64() {
            block["level"] = (level.floor().clamp(1.0, 6.0) as u8).into();
        }
        if let Some(media) = identifier(either(row, "mediaId", "assetId")) {
            block["mediaId"] = media.into();
        }
        if let Some(file) = identifier(&row["fileId"]) {
            block["fileId"] = file.into();
        }
        let payload = either(row, "payload", "data");
        if payload.is_object() {
            block["payload"] = payload.clone();
        }
        let children = either(row, "blocks", "children");
        if children.is_array() {
            block["blocks"] = Value::Array(parse(children, &id, bytes_left, preserve_text)?);
        }
        block["blockId"] = id.into();
        out.push(block);
    }
    Ok(out)
}
