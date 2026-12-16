use super::{Error, Result, Value, invalid, json, revision};

fn dimension(v: &Value, key: &str) -> bool {
    v.get(key)
        .is_none_or(|n| n.as_u64().is_some_and(|n| (1..=10000).contains(&n)))
}
fn range(input: &Value, start: &str, end: &str) -> bool {
    matches!((revision(&input[start]),revision(&input[end])),(Ok(a),Ok(b)) if a<b)
}
/// Validate every supplied bound before invoking a renderer. A legal
/// recipe may still need a processor that this deployment lacks.
pub fn validate_recipe(recipe: &Value) -> Result<()> {
    match recipe["kind"].as_str() {
        Some("image") => {
            if !recipe["watermark"].is_boolean()
                || !dimension(recipe, "maxWidth")
                || !dimension(recipe, "maxHeight")
                || recipe
                    .get("blur")
                    .is_some_and(|b| !b.as_f64().is_some_and(|n| (0.0..=100.0).contains(&n)))
            {
                return Err(invalid("Invalid image preview recipe."));
            }
        }
        Some("uploaded_prepared" | "independent") => {
            if recipe["regenerable"] != false {
                return Err(invalid(
                    "Uploaded and independent previews have no inferred regeneration recipe.",
                ));
            }
        }
        Some("text") => {
            if !range(recipe, "start", "end") {
                return Err(invalid("Choose an exact non-empty text range."));
            }
        }
        Some("time_range") => {
            if !range(recipe, "startMs", "endMs") || !dimension(recipe, "maxHeight") {
                return Err(invalid("Choose an exact non-empty time range."));
            }
        }
        _ => return Err(invalid("Choose a supported preview recipe.")),
    }
    Ok(())
}

pub(super) fn excerpt(work: &Value, id: &str, recipe: &Value) -> Result<Value> {
    let saved = work["body"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let value = if item["text"].is_null() {
                &item["quote"]
            } else {
                &item["text"]
            };
            if value.is_null() {
                Ok("")
            } else {
                value.as_str().ok_or(Error::InvalidInput)
            }
        })
        .collect::<super::super::super::Result<Vec<_>>>()?
        .join("\n");
    let units = saved.encode_utf16().collect::<Vec<_>>();
    let start = usize::try_from(revision(&recipe["start"])?)
        .map_err(|_| invalid("Choose an exact non-empty text range."))?;
    let end = usize::try_from(revision(&recipe["end"])?)
        .map_err(|_| invalid("The excerpt exceeds the saved text."))?;
    let selected = units
        .get(start..end)
        .ok_or_else(|| invalid("The excerpt exceeds the saved text."))?;
    let value = String::from_utf16(selected)
        .map_err(|_| invalid("Choose an exact non-empty text range."))?;
    Ok(json!({"blockId":format!("excerpt-{id}"),"type":"paragraph","text":value}))
}
