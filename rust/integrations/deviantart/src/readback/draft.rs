use super::{Error, Observation, read_description};
use serde_json::{Value, json};

fn state(html: &str) -> Result<Value, Error> {
    if html.len() > 2_000_000 {
        return Err(Error::Budget);
    }
    let text = html
        .split_once("window.__INITIAL_STATE__")
        .and_then(|(_, rest)| rest.split_once("JSON.parse("))
        .and_then(|(_, arg)| arg.strip_prefix('"'))
        .ok_or(Error::InvalidData)?;
    let mut bytes = text.bytes();
    let mut literal = vec![b'"'];
    while let Some(b) = bytes.next() {
        match b {
            b'"' => {
                literal.push(b);
                let json: String =
                    serde_json::from_slice(&literal).map_err(|_| Error::InvalidData)?;
                return serde_json::from_str(&json).map_err(|_| Error::InvalidData);
            }
            b'\\' => match bytes.next().ok_or(Error::InvalidData)? {
                b'\'' => literal.push(b'\''),
                b'x' | b'X' => {
                    literal.extend_from_slice(b"\\u00");
                    for _ in 0..2 {
                        let hex = bytes
                            .next()
                            .filter(u8::is_ascii_hexdigit)
                            .ok_or(Error::InvalidData)?;
                        literal.push(hex);
                    }
                }
                other => literal.extend([b'\\', other]),
            },
            other => literal.push(other),
        }
    }
    Err(Error::InvalidData)
}

fn identifier(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|n| n.to_string()))
}

fn author(entities: &Value, reference: &Value) -> Option<Value> {
    let user = if reference.is_object() {
        reference
    } else {
        entities["user"].get(identifier(reference)?)?
    };
    let mut out = json!({});
    if let Some(id) = user["userid"].as_str().or_else(|| user["uuid"].as_str()) {
        out["userid"] = json!(id);
    }
    if let Some(name) = user["username"].as_str() {
        out["username"] = json!(name);
    }
    Some(out)
}

/// Read the page as data. A redirect, a published item, an ambiguous
/// identity or an unrecognized editor format is not an editable draft.
pub fn draft(expected_id: &str, html: &str) -> Result<Observation, Error> {
    let id = expected_id
        .strip_prefix("stash:")
        .filter(|s| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(Error::Identity)?;
    let state = state(html)?;
    let entities = &state["@@entities"];
    let rows = entities["deviation"]
        .as_object()
        .ok_or(Error::InvalidData)?;
    let mut matching = rows
        .iter()
        .filter(|(_, row)| identifier(&row["stashPrivateid"]).as_deref() == Some(id));
    let (key, row) = matching.next().ok_or(Error::Identity)?;
    if matching.next().is_some() {
        return Err(Error::Identity);
    }
    if row["isPublished"] != false {
        return Err(Error::NotDraft);
    }
    let title = row["title"].as_str().ok_or(Error::InvalidData)?;
    let extended = &entities["deviationExtended"][key];
    let data = &extended["descriptionText"]["html"];
    let markup = data["markup"].as_str().ok_or(Error::InvalidData)?;
    let format = match data.get("type") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().ok_or(Error::UnsupportedFormat)?),
    };
    let description = read_description(markup, format)?;
    let fields = extended
        .get("tags")
        .filter(|v| !v.is_null())
        .or_else(|| row.get("tags").filter(|v| !v.is_null()));
    let tags = fields
        .map(|value| super::tag_list(value, ["name", "tag_name"]))
        .transpose()?
        .unwrap_or_default();
    let mut metadata = json!({"stash_itemid":id,"stash_tags_known":fields.is_some()});
    if let Some(user) = author(entities, &row["author"]) {
        metadata["author"] = user;
    }
    if let Some(uuid) = extended["deviationUuid"].as_str() {
        metadata["stash_deviationid"] = json!(uuid);
    }
    for (key, label) in [
        ("isAiGenerated", "is_ai_generated"),
        ("isAiUseDisallowed", "noai"),
    ] {
        if let Some(flag) = row.get(key) {
            if !flag.is_boolean() && !flag.is_null() {
                return Err(Error::InvalidData);
            }
            metadata[label] = flag.clone();
        }
    }
    Ok(Observation {
        remote_id: expected_id.to_owned(),
        title: title.to_owned(),
        description: Some(description),
        tags,
        metadata,
    })
}
