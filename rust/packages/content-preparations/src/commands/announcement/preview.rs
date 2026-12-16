//! A review only describes the individual image and file reads. Receipt
//! metadata and physical addresses stay with the private release.
use super::{
    Documents, Record, Result, Studio, Value, fingerprint, json, list, scoped, text, unavailable,
    wrong_home,
};
use std::collections::HashSet;

pub(in crate::commands) fn project(block: &Value, keys: &[&str]) -> Value {
    let mut safe = json!({});
    for key in keys {
        if let Some(v) = block.get(*key) {
            safe[*key] = v.clone();
        }
    }
    safe
}

fn capture(view: &impl Studio, sources: &mut Value, block: &Value) -> Result<()> {
    if let Some(id) = block["sourceAssetId"].as_str() {
        let asset = view.asset(id)?.ok_or_else(unavailable)?;
        if asset["assetId"] != id
            || !scoped(view, &asset)
            || wrong_home(view, &asset)
            || asset["status"] != "ready"
            || !asset["deletedAt"].is_null()
            || !asset["replacedByAssetId"].is_null()
        {
            return Err(unavailable());
        }
        sources[id] = json!(fingerprint(&asset));
    }
    if let Some(id) = block["sourceWorkId"].as_str() {
        let work = view.read(Record::Work, id)?.ok_or_else(unavailable)?;
        if !super::super::representations::active(view, &work, id) {
            return Err(unavailable());
        }
        sources[format!("work:{id}")] = json!(fingerprint(&work));
    }
    Ok(())
}

// Publication review also freezes the selected sources before resolving
// destinations. An unsent draft has no delivery destinations.
pub(in crate::commands) fn selection(
    view: &impl Studio,
    draft: &Value,
    media: &Value,
    release: &mut Value,
) -> Result<()> {
    let sources = &mut release["announcementMediaSources"];
    match media["mode"].as_str() {
        Some("managed_previews") => {
            for asset in list(&media["assets"])? {
                let id = text(&asset["assetId"])?;
                capture(view, sources, &json!({"sourceAssetId":id}))?;
            }
        }
        Some("cover") => {
            let id = list(&draft["previews"])?
                .iter()
                .find_map(|p| p["previewCollectionId"].as_str())
                .or_else(|| {
                    draft["units"]
                        .as_array()?
                        .iter()
                        .find(|u| u["kind"] == "collection")?["id"]
                        .as_str()
                })
                .ok_or_else(unavailable)?;
            let row = view.read(Record::Collection, id)?.ok_or_else(unavailable)?;
            if row["collectionId"] != id || !scoped(view, &row) || wrong_home(view, &row) {
                return Err(unavailable());
            }
            let cover = row
                .get("coverImage")
                .filter(|v| !v.is_null())
                .or_else(|| row.get("coverAssetId"))
                .ok_or_else(unavailable)?;
            sources[format!("collection:{id}")] = json!(fingerprint(cover));
        }
        _ => (),
    }
    Ok(())
}

pub(super) fn freeze(
    view: &impl Studio,
    host: &impl Documents,
    selected: &[&Value],
    content: &Value,
    url: &str,
    release: &mut Value,
) -> Result<Vec<Value>> {
    let mut documents = Vec::new();
    if selected.is_empty() {
        documents.push((
            "draft",
            "Unsent announcement draft",
            content["document"].clone(),
        ));
    } else {
        for option in selected {
            let id = text(&option["communityDestinationId"])?;
            let template = content["destinationDocuments"]
                .get(id)
                .unwrap_or(&content["document"]);
            documents.push((
                id,
                text(&option["displayName"])?,
                host.for_destination(template, id)?,
            ));
        }
    }
    let mut previews = Vec::new();
    let mut stored = json!({});
    let mut sources = json!({});
    for (id, label, document) in documents {
        if document["version"] != 1 {
            return Err(unavailable());
        }
        let mut media = Vec::new();
        let mut images = Vec::new();
        let mut files = Vec::new();
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        for block in list(&document["blocks"])? {
            let block_id = text(&block["id"])?;
            if !seen.insert(block_id) {
                return Err(unavailable());
            }
            let kind = text(&block["type"])?;
            // A link or text block is projected directly. A host must
            // never put private alias or receipt fields on such a block.
            if !matches!(kind, "image" | "file")
                && [
                    "receipt",
                    "privateKey",
                    "mediaKey",
                    "imageVersions",
                    "sourceMediaKey",
                ]
                .iter()
                .any(|key| block.get(*key).is_some())
            {
                return Err(unavailable());
            }
            if matches!(kind, "image" | "file" | "video") {
                capture(view, &mut sources, block)?;
                media.push(block);
            }
            if matches!(kind, "image" | "file") {
                parts.push(project(
                    block,
                    &["id", "type", "alt", "filename", "caption"],
                ));
                if kind == "image" {
                    let mut image = project(block, &["id", "caption"]);
                    image["altText"] = json!(block["alt"].as_str().unwrap_or(""));
                    images.push(image);
                } else {
                    let mut file = project(block, &["id", "mime"]);
                    file["filename"] = json!(block["filename"].as_str().unwrap_or("Attachment"));
                    if let Some(bytes) = block.get("sizeBytes") {
                        file["bytes"] = bytes.clone();
                    }
                    files.push(file);
                }
            } else {
                parts.push(block.clone());
            }
        }
        stored[id] = json!(media);
        previews.push(json!({"step":"initial","destinationId":id,"label":label,"document":{"version":1,"blocks":parts},
            "url":url,"text":"","representationId":format!("announcement-initial-{id}"),"images":images,"files":files}));
    }
    release["announcementMedia"] = json!({"initial":stored,"follow_up":{}});
    release["announcementMediaSources"] = sources;
    Ok(previews)
}
