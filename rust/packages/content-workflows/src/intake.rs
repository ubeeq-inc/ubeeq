use super::{ReadError::InvalidRecord, Result};
use serde_json::{Value, json};

// Match the editor's suffix grammar. The extension is removed once, and
// only a delimiter followed by an entire marker and optional digits folds.
fn stem(name: &str) -> String {
    let base = name
        .rsplit_once('.')
        .filter(|(_, ext)| !ext.is_empty())
        .map_or(name, |(base, _)| base);
    let digits = base.trim_end_matches(|c: char| c.is_ascii_digit());
    let marked = if digits.len() == base.len() {
        base
    } else {
        digits.strip_suffix(['-', '_', ' ']).unwrap_or(digits)
    };
    let prefix = marked
        .rsplit_once(['-', '_', ' '])
        .and_then(|(prefix, tag)| {
            matches!(
                tag.to_ascii_lowercase().as_str(),
                "preview"
                    | "watermarked"
                    | "thumb"
                    | "thumbnail"
                    | "sample"
                    | "cover"
                    | "original"
                    | "full"
            )
            .then_some(prefix)
        });
    prefix.unwrap_or(base).to_lowercase()
}

pub(super) fn infer(entry: &Value, objects: &[Value]) -> Result<Value> {
    let mut count = 0;
    let mut references_collection = false;
    for o in objects {
        if o["role"] == "original" {
            count += 1;
            references_collection |= o["existingCollection"].is_object();
        }
    }
    let intent = entry["intent"].as_str().ok_or(InvalidRecord)?;
    let (arrangement, choice) = if let Some(target) = entry.get("target") {
        (target["kind"].as_str().ok_or(InvalidRecord)?, false)
    } else if references_collection {
        ("collection", intent == "work" || count > 1)
    } else if matches!(intent, "work" | "collection") {
        (intent, false)
    } else if count > 1 {
        ("collection", true)
    } else {
        ("work", false)
    };
    Ok(json!({"arrangement":arrangement,"needsChoice":choice,"primaryCount":count}))
}

pub(super) fn suggest(entry: &Value, objects: &Value) -> Result<(Value, Value)> {
    let objects = objects
        .as_array()
        .filter(|v| v.len() <= 250)
        .ok_or(InvalidRecord)?;
    let mut names = Vec::with_capacity(objects.len());
    for o in objects {
        let name = o["filename"].as_str().ok_or(InvalidRecord)?;
        let id = o["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(InvalidRecord)?;
        let original = o["role"] == "original";
        let lower = name.to_ascii_lowercase();
        let preview = ["preview", "watermarked", "thumb", "sample"]
            .iter()
            .any(|tag| lower.contains(tag));
        names.push((id, original, preview, stem(name)));
    }
    let mut pairs = Vec::new();
    for (id, _, preview, key) in &names {
        if !preview {
            continue;
        }
        let candidates: Vec<_> = names
            .iter()
            .filter_map(|(other, primary, _, k)| {
                (*primary && other != id && k == key).then_some(*other)
            })
            .collect();
        pairs.push(json!({"objectId":id,"candidateIds":candidates}));
    }
    Ok((infer(entry, objects)?, Value::Array(pairs)))
}
