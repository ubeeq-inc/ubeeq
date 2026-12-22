use super::*;
use icu_normalizer::ComposingNormalizer;
use regex::Regex;
use ubeeq_profile_content::{limited_rich_text_to_plain_text, sanitize_limited_rich_text, trim};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Description,
    Cover,
}
pub const FIELDS: [Field; 3] = [Field::Title, Field::Description, Field::Cover];
impl Field {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Description => "description",
            Self::Cover => "cover",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        FIELDS.into_iter().find(|f| f.name() == name)
    }
}
pub fn selected_fields(value: &Value) -> Result<Vec<Field>> {
    let invalid = || Error::invalid("Choose title, description, or cover.");
    let mut fields = vec![];
    for name in value
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(invalid)?
    {
        let field = name.as_str().and_then(Field::parse).ok_or_else(invalid)?;
        if !fields.contains(&field) {
            fields.push(field);
        }
    }
    Ok(fields)
}

pub fn native_metadata(c: &Value) -> Value {
    let cover = if c["coverImage"].is_object() {
        json!({"kind":"native","image":c["coverImage"]})
    } else if let Some(id) = c["coverAssetId"].as_str().filter(|s| !s.is_empty()) {
        json!({"kind":"asset","assetId":id})
    } else {
        Value::Null
    };
    json!({"title":c["title"],"description":c["description"],"cover":cover})
}
pub fn cells_from_values(values: &Value) -> Value {
    Value::Object(
        FIELDS
            .into_iter()
            .map(|f| {
                (
                    f.name().to_owned(),
                    json!({"available":true,"value":values[f.name()]}),
                )
            })
            .collect(),
    )
}

pub fn description_to_plain_text(text: &str) -> String {
    static END: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)</(?:p|div|li)[\s\x{feff}&&[^\x{85}]]*>").unwrap());
    limited_rich_text_to_plain_text(&END.replace_all(text, "<br>"))
}
pub fn plain_description_to_rich_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "<br>")
}
pub fn project_value(field: Field, value: &Value, endpoint: &Value) -> Value {
    if field == Field::Description
        && endpoint["kind"] == "platform"
        && let Some(text) = value.as_str()
    {
        return Value::String(description_to_plain_text(text));
    }
    value.clone()
}
pub fn normalized_metadata(field: Field, value: &Value) -> Value {
    if field == Field::Description && value.is_null() {
        return json!("");
    }
    if let Some(text) = value.as_str() {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        return Value::String(ComposingNormalizer::new_nfc().normalize(&text).into_owned());
    }
    let mut next = value.clone();
    if field == Field::Cover
        && value["kind"] == "native"
        && let Some(image) = next.get_mut("image").and_then(Value::as_object_mut)
    {
        image.remove("updatedAt");
        return json!({"kind":"native","image":image});
    }
    next
}
pub fn field_hash(field: Field, value: &Value) -> String {
    metadata_hash(&normalized_metadata(field, value))
}
fn present(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.is_empty())
}

fn validate_cover(value: &Value) -> Result<()> {
    let image = &value["image"];
    match value["kind"].as_str() {
        Some("remote")
            if !present(&value["identity"])
                || !value["url"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("https://")) =>
        {
            Err(Error::invalid("Choose a supported secure remote cover."))
        }
        Some("asset") if !present(&value["assetId"]) => {
            Err(Error::invalid("Choose an existing cover asset."))
        }
        Some("native")
            if !present(&image["sourceKey"])
                || ["desktop", "tablet", "mobile"]
                    .into_iter()
                    .any(|s| !present(&image["renditionKeys"][s])) =>
        {
            Err(Error::invalid("Choose an existing saved collection cover."))
        }
        Some("native" | "asset" | "remote") => Ok(()),
        _ => Err(Error::invalid("Choose a supported saved cover reference.")),
    }
}
pub fn assert_metadata_patch(patch: &Value) -> Result<()> {
    let Some(fields) = patch
        .as_object()
        .filter(|p| p.keys().all(|k| Field::parse(k).is_some()))
    else {
        return Err(Error::new(
            "unsupported_field",
            "Only collection title, description, and cover may be changed.",
        ));
    };
    for (field, value) in fields {
        match field.as_str() {
            "title"
                if value
                    .as_str()
                    .is_none_or(|s| trim(s).is_empty() || s.encode_utf16().count() > 200) =>
            {
                return Err(Error::invalid(
                    "Enter a collection title of up to 200 characters.",
                ));
            }
            "description"
                if !value.is_null()
                    && value.as_str().is_none_or(|s| {
                        s.encode_utf16().count() > 100_000
                            || limited_rich_text_to_plain_text(s).encode_utf16().count() > 20_000
                    }) =>
            {
                return Err(Error::invalid(
                    "Enter a description of up to 20,000 text characters.",
                ));
            }
            "cover" if !value.is_null() => validate_cover(value)?,
            _ => (),
        }
    }
    Ok(())
}

pub fn assert_editable_metadata(state: &Value, fields: &[Field]) -> Result<()> {
    let rows = state["connections"].as_array().ok_or_else(stale)?;
    if let Some(source) = rows
        .iter()
        .find(|r| r["role"] == "SOURCE" && r["lifecycle"] != "DETACHED")
    {
        let managed = selected_fields(&source["fields"])?;
        if fields.iter().any(|f| managed.contains(f)) {
            let platform = source["endpoint"]["platform"].as_str().ok_or_else(stale)?;
            return Err(Error::invalid(format!(
                "Change management before editing fields managed on {platform}."
            )));
        }
    }
    Ok(())
}

/// Preserve the last public projection separately from mutable values.
pub fn apply_native_metadata(c: &Value, patch: &Value, at: &str) -> Result<Value> {
    assert_metadata_patch(patch)?;
    let mut next = c.clone();
    let record = next.as_object_mut().ok_or_else(stale)?;
    if c["publicMetadata"].is_null() {
        record.insert("publicMetadata".into(), native_metadata(c));
    }
    for key in ["revision", "metadataRevision"] {
        record.insert(key.into(), json!(increment(&c[key])?));
    }
    record.insert("updatedAt".into(), json!(at));
    if let Some(title) = patch.get("title") {
        record.insert("title".into(), title.clone());
    }
    if let Some(description) = patch.get("description") {
        record.remove("description");
        if let Some(text) = description.as_str() {
            record.insert(
                "description".into(),
                Value::String(sanitize_limited_rich_text(text, 20_000).unwrap_or_default()),
            );
        }
    }
    if let Some(cover) = patch.get("cover") {
        record.remove("coverAssetId");
        record.remove("coverImage");
        let pair = match cover["kind"].as_str() {
            Some("native") => Some(("coverImage", "image")),
            Some("asset") => Some(("coverAssetId", "assetId")),
            _ if cover.is_null() => None,
            _ => {
                return Err(Error::new(
                    "unsupported_field",
                    "This remote cover cannot be stored safely by the installed asset adapter.",
                ));
            }
        };
        if let Some((name, field)) = pair {
            record.insert(name.into(), cover[field].clone());
        }
    }
    Ok(next)
}
