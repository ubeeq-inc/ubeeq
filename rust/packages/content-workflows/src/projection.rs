//! Explicit projections keep storage envelopes and command receipts out of the
//! editor. Rich block payloads and template maps are authored JSON.
use super::{ReadError::InvalidRecord, Result};
use serde_json::{Value, json};
mod settings;

fn fields(row: &Value, keys: &str) -> Result<Value> {
    if !row.is_object() {
        return Err(InvalidRecord);
    }
    let mut result = json!({});
    for key in keys.split_ascii_whitespace() {
        if let Some(v) = row.get(key) {
            if v.is_array() || v.is_object() {
                return Err(InvalidRecord);
            }
            result[key] = v.clone();
        }
    }
    Ok(result)
}
fn copy_into(
    source: &Value,
    dest: &mut Value,
    key: &str,
    project: impl FnOnce(&Value) -> Result<Value>,
) -> Result<()> {
    if let Some(value) = source.get(key) {
        dest[key] = project(value)?;
    }
    Ok(())
}
fn array(value: &Value, project: impl Fn(&Value) -> Result<Value>) -> Result<Value> {
    value
        .as_array()
        .ok_or(InvalidRecord)?
        .iter()
        .map(project)
        .collect::<Result<_>>()
        .map(Value::Array)
}
fn strings(value: &Value) -> Result<Value> {
    array(value, |v| {
        if v.is_string() {
            Ok(v.clone())
        } else {
            Err(InvalidRecord)
        }
    })
}

// Recursion is limited even for an untrusted adapter. Opaque configuration
// maps may carry block or destination identifiers but never backend secrets.
fn authored(value: &Value) -> Result<Value> {
    fn check(value: &Value, depth: u8) -> Result<()> {
        if depth > 64 {
            return Err(InvalidRecord);
        }
        match value {
            Value::Object(map) => {
                for (key, v) in map {
                    let normalized = key.to_ascii_lowercase().replace(['-', '_'], "");
                    if matches!(
                        normalized.as_str(),
                        "secret"
                            | "credentials"
                            | "clientsecret"
                            | "token"
                            | "accesstoken"
                            | "refreshtoken"
                            | "apikey"
                            | "authorization"
                            | "password"
                            | "privatekey"
                            | "signedurl"
                            | "presignedurl"
                            | "storagekey"
                            | "objectkey"
                            | "storagebucket"
                            | "bucket"
                            | "s3key"
                    ) {
                        return Err(InvalidRecord);
                    }
                    check(v, depth + 1)?;
                }
            }
            Value::Array(a) => {
                for v in a {
                    check(v, depth + 1)?
                }
            }
            _ => (),
        }
        Ok(())
    }
    check(value, 0)?;
    Ok(value.clone())
}

fn unit(row: &Value) -> Result<Value> {
    if !matches!(row["kind"].as_str(), Some("work" | "collection"))
        || row["id"].as_str().is_none_or(str::is_empty)
        || row["revision"].as_u64().is_none()
    {
        return Err(InvalidRecord);
    }
    fields(row, "kind id revision")
}
fn units(value: &Value) -> Result<Value> {
    array(value, unit)
}

fn base(row: &Value) -> Result<()> {
    if row["schemaVersion"] != 1
        || row["id"].as_str().is_none_or(str::is_empty)
        || !matches!(row["revision"].as_u64(), Some(1..=9_007_199_254_740_991))
    {
        return Err(InvalidRecord);
    }
    Ok(())
}
pub(super) fn summary(row: &Value) -> Result<Value> {
    base(row)?;
    if row.get("title").is_some_and(|v| !v.is_string())
        || !row["updatedAt"].is_string()
        || !row["entry"]["intent"].is_string()
        || row.get("checkpoint").is_some_and(|v| !v.is_string())
        || !row["state"].is_string()
    {
        return Err(InvalidRecord);
    }
    let mut d = fields(row, "id title revision checkpoint state updatedAt")?;
    let mut entry = fields(&row["entry"], "intent returnPath")?;
    copy_into(&row["entry"], &mut entry, "target", unit)?;
    d["entry"] = entry;
    d["units"] = units(&row["units"])?;
    Ok(d)
}
fn object(o: &Value) -> Result<Value> {
    let mut projected = fields(
        o,
        "id operationId filename media role state sourceFileId checksum provenance text title error",
    )?;
    for key in ["existingWork", "existingCollection", "result"] {
        copy_into(o, &mut projected, key, unit)?;
    }
    copy_into(o, &mut projected, "targets", strings)?;
    copy_into(o, &mut projected, "body", authored)?;
    Ok(projected)
}

fn preview(p: &Value) -> Result<Value> {
    let mut result = fields(p, "id revision offeringId previewCollectionId")?;
    result["target"] = unit(&p["target"])?;
    copy_into(p, &mut result, "representationIds", strings)?;
    result["components"] = array(&p["components"], |c| {
        let mut component = fields(c, "intakeId assetId workId sourceRevision")?;
        component["recipe"] = fields(
            &c["recipe"],
            "kind regenerable maxWidth maxHeight watermark blur start end startMs endMs",
        )?;
        Ok(component)
    })?;
    Ok(result)
}

fn changes(c: &Value) -> Result<Value> {
    let mut result = fields(c, "id primaryId state")?;
    result["target"] = unit(&c["target"])?;
    result["orderedIds"] = strings(&c["orderedIds"])?;
    result["additions"] = strings(&c["additions"])?;
    result["replacements"] = array(&c["replacements"], |x| fields(x, "previousId nextId"))?;
    copy_into(c, &mut result, "componentMetadata", |map| {
        let mut entries = json!({});
        for (id, v) in map.as_object().ok_or(InvalidRecord)? {
            entries[id] = fields(v, "caption altText")?;
        }
        Ok(entries)
    })?;
    Ok(result)
}
pub(super) fn draft(row: &Value) -> Result<Value> {
    let mut d = summary(row)?;
    let other = fields(
        row,
        "schemaVersion tenantId creatorId actorId createdAt arrangement arrangementConfirmed collectionType",
    )?;
    for (key, value) in other.as_object().ok_or(InvalidRecord)? {
        d[key] = value.clone()
    }
    d["objects"] = array(&row["objects"], object)?;
    d["settings"] = settings::project(&row["settings"], false)?;
    d["operationIds"] = strings(&row["operationIds"])?;
    d["previews"] = array(&row["previews"], preview)?;
    copy_into(row, &mut d, "preset", |v| fields(v, "id revision name"))?;
    copy_into(row, &mut d, "changes", changes)?;
    copy_into(row, &mut d, "hierarchy", |v| {
        let mut result = fields(v, "state")?;
        result["children"] = units(&v["children"])?;
        Ok(result)
    })?;
    copy_into(row, &mut d, "releaseScope", |v| {
        let mut scope = json!({"workIds":strings(&v["workIds"])?});
        copy_into(v, &mut scope, "componentIds", strings)?;
        Ok(scope)
    })?;
    copy_into(row, &mut d, "review", |v| {
        let mut review = fields(v, "id workflowRevision fingerprint expiresAt action")?;
        review["targets"] = units(&v["targets"])?;
        review["blockers"] = array(&v["blockers"], |b| fields(b, "code message objectId"))?;
        Ok(review)
    })?;
    Ok(d)
}

pub(super) fn preset(row: &Value) -> Result<Value> {
    base(row)?;
    if !row["name"].is_string() || !row["archived"].is_boolean() || !row["isDefault"].is_boolean() {
        return Err(InvalidRecord);
    }
    let mut p = fields(
        row,
        "id creatorId name schemaVersion revision isDefault archived",
    )?;
    p["applicability"] = fields(
        &row["applicability"],
        "arrangement media collectionType previewOrigin",
    )?;
    p["settings"] = settings::project(&row["settings"], true)?;
    Ok(p)
}
