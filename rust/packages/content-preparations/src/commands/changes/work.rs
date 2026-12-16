use super::super::super::assemble::source_asset;
use super::{
    Change, Editor, Error, Failure, HashMap, HashSet, Record, Result, Value, conflict, fingerprint,
    held, identifier, json, list, objects, revision, scoped, text,
};

fn changed() -> Failure {
    held("A component changed or is unavailable.")
}
fn missing() -> Failure {
    held("A staged component is unavailable or changed.")
}

fn attachment(view: &impl Editor, asset: &Value, work: &str) -> Result<Value> {
    let link = &asset["attachment"];
    if !scoped(view, asset)
        || asset["status"] != "ready"
        || !asset["deletedAt"].is_null()
        || !asset["replacedByAssetId"].is_null()
        || !link["replacedByAssetId"].is_null()
        || link["assetId"] != asset["assetId"]
        || link["workId"] != work
        || !link["role"].is_string()
    {
        return Err(changed());
    }
    Ok(link.clone())
}

fn staged(
    view: &impl Editor,
    draft: &Value,
    work: &Value,
    object: &Value,
    canonical: &mut Vec<Change>,
) -> Result<Value> {
    let file_id =
        identifier(object["sourceFileId"].as_str().unwrap_or_default()).map_err(|_| missing())?;
    let file = view
        .read(Record::SourceFile, file_id)?
        .ok_or_else(missing)?;
    if !objects::file_ok(view, file_id, &file)
        || file["uploadState"] != "ready"
        || file.get("cellId").is_some_and(|c| c != view.scope().cell)
    {
        return Err(missing());
    }
    // A review authenticates intent. Only the current source or an
    // independent, matching inspection can vouch for the stored bytes.
    let checksum = object["checksum"]
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
        .ok_or_else(missing)?;
    if file["checksumSha256"].is_null() {
        let inspected = view.inspection(file_id)?.ok_or_else(missing)?;
        if inspected.file != file || inspected.checksum != checksum {
            return Err(missing());
        }
    } else if file["checksumSha256"] != checksum {
        return Err(missing());
    }
    let asset_id = &fingerprint(&json!([work["workId"], file_id]))[..40];
    let asset = source_asset(
        view,
        draft,
        object,
        &file,
        asset_id,
        text(&work["updatedAt"])?,
    )?;
    if let Some(existing) = view.asset(asset_id)? {
        if !scoped(view, &existing)
            || existing["assetId"] != asset_id
            || existing["status"] != "ready"
            || !existing["deletedAt"].is_null()
            || !existing["replacedByAssetId"].is_null()
            || existing["storage"] != asset["storage"]
            || existing["checksumSha256"] != asset["checksumSha256"]
            || existing["metadata"]["sourceFileId"] != file_id
            || existing["sizeBytes"] != asset["sizeBytes"]
        {
            return Err(changed());
        }
    } else {
        canonical.push(Change::CreateAsset { asset });
    }
    Ok(
        json!({"workId":work["workId"],"assetId":asset_id,"role":if object["role"]=="attachment"{"attachment"}else{"content"}}),
    )
}

fn write_text(body: &mut Vec<Value>, object: &Value) -> Result<()> {
    let id = text(&object["id"])?;
    if body.iter().any(|b| b["blockId"] == id) {
        return Ok(());
    }
    if let Some(blocks) = object["body"].as_array().filter(|v| !v.is_empty()) {
        for (i, b) in blocks.iter().enumerate() {
            if !b.is_object() {
                return Err(changed());
            }
            let mut b = b.clone();
            b["blockId"] = if i == 0 {
                json!(id)
            } else {
                json!(format!("{id}-{i}"))
            };
            body.push(b);
        }
    } else {
        let mut block = json!({"blockId":id,"type":"paragraph"});
        if let Some(value) = object.get("text") {
            block["text"] = value.clone();
        }
        body.push(block);
    }
    Ok(())
}

fn edit_link(
    link: &mut Value,
    changes: &Value,
    selected: &str,
    primary: Option<&str>,
    position: usize,
) -> Result<()> {
    if let Some(metadata) = changes["componentMetadata"].get(selected) {
        for (name, value) in metadata.as_object().ok_or(Error::InvalidInput)? {
            if !matches!(name.as_str(), "caption" | "altText")
                || !value
                    .as_str()
                    .is_some_and(|s| s.encode_utf16().count() <= 2000)
            {
                return Err(changed());
            }
            link[name] = value.clone();
        }
    }
    link["position"] = json!(position);
    if primary == Some(selected) {
        link["role"] = json!("primary");
    } else if link["role"] == "primary" {
        link["role"] = json!("content");
    }
    Ok(())
}

pub(super) fn revise(
    view: &impl Editor,
    draft: &mut Value,
    mut work: Value,
    ordered: &[String],
    canonical: &mut Vec<Change>,
) -> Result<Vec<String>> {
    let work_id = identifier(text(&work["workId"])?)?.to_owned();
    let previous_revision = revision(&draft["changes"]["target"]["revision"])?;
    let assets = view.components(&work_id)?;
    let mut existing = HashMap::new();
    let mut body = if work["body"].is_null() {
        vec![]
    } else {
        list(&work["body"])?.to_vec()
    };
    let held_refs = super::super::blocks::references(&body);
    for asset in &assets {
        let id = identifier(text(&asset["assetId"])?)?;
        if !scoped(view, asset)
            || asset["attachment"]["workId"] != work_id
            || asset["attachment"]["assetId"] != id
            || existing.insert(id, asset).is_some()
        {
            return Err(changed());
        }
        if !ordered.iter().any(|v| v == id) && held_refs.contains(id) {
            return Err(held(
                "A removed component is still used by the saved body. Update those references first.",
            ));
        }
    }
    let changes = &draft["changes"];
    let primary = changes["primaryId"]
        .as_str()
        .or(work["primaryAssetId"].as_str())
        .or_else(|| ordered.first().map(String::as_str));
    let updated = json!({"kind":"work","id":work_id,"revision":work["revision"]});
    let mut resolved = HashMap::new();
    let mut ids = vec![];
    let mut changed_items = HashSet::new();
    for selected in ordered {
        let intake = list(&draft["objects"])?
            .iter()
            .find(|v| v["id"] == *selected);
        let mut link = if let Some(asset) = existing.get(selected.as_str()) {
            attachment(view, asset, &work_id)?
        } else {
            let object = intake
                .filter(|v| {
                    matches!(
                        v["role"].as_str(),
                        Some("original" | "attachment" | "cover")
                    )
                })
                .ok_or_else(missing)?;
            if object["provenance"] == "authored" {
                write_text(&mut body, object)?;
                changed_items.insert(selected.as_str());
                continue;
            }
            staged(view, draft, &work, object, canonical)?
        };
        let id = identifier(text(&link["assetId"])?)?.to_owned();
        if ids.contains(&id) {
            return Err(conflict());
        }
        edit_link(&mut link, changes, selected, primary, ids.len())?;
        if intake.is_some() {
            changed_items.insert(selected.as_str());
        }
        ids.push(id.clone());
        resolved.insert(selected.as_str(), id);
        canonical.push(Change::Attach { attachment: link });
    }
    for asset in assets {
        let id = text(&asset["assetId"])?;
        if !ids.iter().any(|v| v == id) {
            canonical.push(Change::Detach {
                work_id: work_id.clone(),
                asset_id: id.to_owned(),
            });
        }
    }
    let next_primary = if let Some(choice) = changes["primaryId"].as_str() {
        resolved.get(choice)
    } else {
        ids.iter()
            .find(|id| work["primaryAssetId"] == **id)
            .or_else(|| ids.first())
    };
    if let Some(id) = next_primary {
        work["primaryAssetId"] = json!(id);
    } else {
        work.as_object_mut()
            .ok_or_else(conflict)?
            .remove("primaryAssetId");
    }
    if ids.len() > 1 && work["kind"] == "image" {
        work["kind"] = json!("gallery");
    }
    work["body"] = Value::Array(body);
    canonical.push(Change::ReviseWork {
        work,
        previous_revision,
    });
    for item in draft["objects"].as_array_mut().ok_or(Error::InvalidInput)? {
        if changed_items.contains(text(&item["id"])?) {
            item["result"] = updated.clone();
        }
    }
    Ok(ids)
}
