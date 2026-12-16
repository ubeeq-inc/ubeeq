//! Intake records and upload completion. Inspect bytes outside the transaction.
//! Compare that observation with a conditional read before using the checksum.
use super::{
    Editor, Error, Record, Result, Value, blocks, bound_target, choices, conflict, error,
    fingerprint, identifier, invalid, json, list,
};

/// The exact source metadata observed while verifying the bytes. This is
/// trusted host input, never a checksum supplied by the editor.
pub struct Inspection {
    pub file: Value,
    pub checksum: String,
}

pub(super) fn file_ok(view: &impl Editor, id: &str, file: &Value) -> bool {
    file["fileId"] == id
        && file["creatorId"] == view.scope().creator
        && file
            .get("tenantId")
            .is_none_or(|v| v == view.scope().tenant)
        && matches!(file["restricted"], Value::Null | Value::Bool(false))
}
fn inspect(view: &impl Editor, id: &str, missing: super::Failure) -> Result<Inspection> {
    identifier(id).map_err(|_| missing)?;
    let check = view.inspection(id)?.ok_or(missing)?;
    if !file_ok(view, id, &check.file) || check.file["uploadState"] != "ready" {
        return Err(missing);
    }
    let current = view.read(Record::SourceFile, id)?.ok_or_else(conflict)?;
    if current != check.file
        || check.checksum.len() != 64
        || !check
            .checksum
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        || !current["checksumSha256"].is_null() && current["checksumSha256"] != check.checksum
    {
        return Err(conflict());
    }
    Ok(check)
}

fn new(d: &Value, op: &str) -> Value {
    let id = fingerprint(&json!([d["id"], op]));
    json!({"id":&id[..40],"operationId":op,"role":"original","targets":[]})
}
fn uploaded(o: &mut Value, file: &Value) {
    o["sourceFileId"] = file["fileId"].clone();
    o["filename"] = json!(string(&file["originalFilename"]).unwrap_or("Uploaded file"));
    o["media"] = json!(match file["sourceKind"].as_str() {
        Some("document") => "literature",
        Some(k @ ("image" | "audio" | "video")) => k,
        _ => "mixed",
    });
    o["provenance"] = json!("uploaded_original");
}
fn string(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}
pub(super) fn stem(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(_, ext)| !ext.is_empty())
        .map(|(stem, _)| stem)
        .unwrap_or(name)
}
fn insert(d: &mut Value, o: Value, title: &str) -> Result<()> {
    if string(&d["title"]).is_none() {
        d["title"] = json!(blocks::bounded(title, 300));
    }
    d["objects"]
        .as_array_mut()
        .ok_or(Error::InvalidInput)?
        .push(o);
    if d["arrangementConfirmed"] != true {
        d["arrangement"] =
            choices::inference(&d["entry"], list(&d["objects"])?)["arrangement"].clone();
    }
    Ok(())
}

fn grouping(view: &impl Editor, d: &mut Value, o: &mut Value, r: &Value) -> Result<()> {
    if r["kind"] != "collection" || d["entry"]["target"]["kind"] == "work" {
        return Err(error(
            400,
            "unsupported_operation",
            "Include child groupings in a Volume.",
        ));
    }
    let row = bound_target(view, r)?;
    let mut children = d["hierarchy"]["children"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if list(&d["objects"])?
        .iter()
        .any(|item| item["existingCollection"]["id"] == r["id"])
        || children.iter().any(|item| item["id"] == r["id"])
    {
        return Err(invalid("This grouping is already included."));
    }
    o["existingCollection"] = r.clone();
    o["filename"] = row["title"].clone();
    o["media"] = json!("mixed");
    o["state"] = json!("reference");
    o["provenance"] = json!("existing");
    d["arrangement"] = json!("collection");
    d["arrangementConfirmed"] = json!(d["entry"]["intent"] != "work");
    d["settings"]["structure"] =
        json!({"collectionType":"volume","order":"intake","cover":"first_eligible_image"});
    children.push(r.clone());
    d["hierarchy"] = json!({"children":children,"state":"draft"});
    Ok(())
}

pub(super) fn add(view: &impl Editor, d: &mut Value, op: &str, input: &Value) -> Result<()> {
    let mut o = new(d, op);
    if let Some(id) = string(&input["sourceFileId"]) {
        let inspected = inspect(
            view,
            id,
            error(
                400,
                "missing_original",
                "Choose a completed, available original owned by this Creator.",
            ),
        )?;
        uploaded(&mut o, &inspected.file);
        o["state"] = json!("ready");
        o["checksum"] = json!(inspected.checksum);
    } else if !input["collection"].is_null() {
        grouping(view, d, &mut o, &input["collection"])?;
    } else if !input["work"].is_null() {
        let r = &input["work"];
        let row = bound_target(view, r)?;
        if r["kind"] != "work" {
            return Err(error(
                400,
                "unsupported_operation",
                "Choose existing Works here; Collection grouping is configured separately.",
            ));
        }
        o["existingWork"] = r.clone();
        o["filename"] = row["title"].clone();
        o["media"] = json!(row["kind"].as_str().unwrap_or("mixed"));
        o["state"] = json!("reference");
        o["provenance"] = json!("existing");
    } else {
        if !matches!(input["media"].as_str(), Some("article" | "literature"))
            || input["text"].as_str().is_none_or(choices::blank)
        {
            return Err(invalid("Write some content or choose a completed upload."));
        }
        o["filename"] = json!(string(&input["title"]).unwrap_or("Writing"));
        if let Some(title) = input.get("title") {
            o["title"] = title.clone();
        }
        o["media"] = input["media"].clone();
        o["text"] = input["text"].clone();
        if let Some(body) = input.get("body") {
            o["body"] = blocks::authored(view, body)?;
        }
        o["state"] = json!("ready");
        o["provenance"] = json!("authored");
    }
    let title = string(&input["title"])
        .unwrap_or(stem(o["filename"].as_str().ok_or(Error::InvalidInput)?))
        .to_owned();
    insert(d, o, &title)
}

pub(super) fn stage(
    view: &impl Editor,
    d: &mut Value,
    op: &str,
    input: &Value,
    at: &str,
) -> Result<(Value, Value)> {
    let id = &fingerprint(&json!([d["id"], op, "source"]))[..40];
    if view.read(Record::SourceFile, id)?.is_some() {
        return Err(conflict());
    }
    let file = view.prepare_upload(id, input, at)?;
    if !file_ok(view, id, &file)
        || file["uploadState"] != "pending"
        || file["revision"] != 1
        || file["downloadable"] != false
        || file["premium"] != false
    {
        return Err(conflict());
    }
    let mut o = new(d, op);
    let object_id = o["id"].clone();
    uploaded(&mut o, &file);
    o["state"] = json!("pending");
    if d["entry"]["intent"] == "preview" {
        o["role"] = json!("preview");
        o["provenance"] = json!("uploaded_prepared");
        if !d["entry"]["target"].is_null() {
            o["targets"] = json!([d["entry"]["target"]["id"]]);
        }
    }
    insert(
        d,
        o,
        stem(string(&file["originalFilename"]).unwrap_or("Untitled content")),
    )?;
    Ok((file, object_id))
}

pub(super) fn complete(view: &impl Editor, d: &mut Value, object_id: &str) -> Result<()> {
    let pending = error(
        409,
        "processing_pending",
        "Complete the staged upload before continuing.",
    );
    let row = d["objects"]
        .as_array_mut()
        .ok_or(Error::InvalidInput)?
        .iter_mut()
        .find(|o| o["id"] == object_id)
        .ok_or(pending)?;
    let id = string(&row["sourceFileId"]).ok_or(pending)?;
    let checked = inspect(view, id, pending)?;
    row["state"] = json!("ready");
    row["checksum"] = json!(checked.checksum);
    Ok(())
}
