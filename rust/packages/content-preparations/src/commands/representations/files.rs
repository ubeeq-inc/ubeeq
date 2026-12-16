use super::{
    Editor, Failure, Media, Record, Result, Value, access_issue, conflict, copy, held, identifier,
    json, objects, revision, scoped, text, unsupported, wrong_cell,
};

fn unavailable() -> Failure {
    held("A content component is unavailable.")
}
fn changed() -> Failure {
    held("A prepared preview is unavailable or changed.")
}
fn image(mime: &Value) -> bool {
    matches!(
        mime.as_str(),
        Some("image/jpeg" | "image/png" | "image/webp" | "image/avif")
    )
}
fn checksum(v: &Value) -> bool {
    v.as_str().is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

pub(super) fn check(view: &impl Editor, asset: &Value, work: &str) -> Result<()> {
    let link = &asset["attachment"];
    if !scoped(view, asset)
        || wrong_cell(view, asset)
        || asset["status"] != "ready"
        || !asset["deletedAt"].is_null()
        || !asset["replacedByAssetId"].is_null()
        || link["assetId"] != asset["assetId"]
        || link["workId"] != work
        || !link["role"].is_string()
        || wrong_cell(view, link)
        || link
            .get("creatorId")
            .is_some_and(|c| c != view.scope().creator)
        || link
            .get("tenantId")
            .is_some_and(|t| t != view.scope().tenant)
        || !link["replacedByAssetId"].is_null()
    {
        return Err(unavailable());
    }
    Ok(())
}

pub(super) fn descriptor(v: &Value) -> Result<()> {
    if !checksum(&v["checksumSha256"]) || revision(&v["sizeBytes"])? == 0 {
        return Err(conflict());
    }
    for key in ["objectKey", "mimeType", "filename"] {
        let item = text(&v[key])?;
        if item.is_empty() || item.chars().any(char::is_control) {
            return Err(conflict());
        }
    }
    Ok(())
}

fn source(view: &impl Editor, asset: &Value, protected: bool) -> Result<()> {
    if !checksum(&asset["checksumSha256"]) {
        return Err(unavailable());
    }
    if let Some(id) = asset["metadata"]["sourceFileId"].as_str() {
        let row = view
            .read(Record::SourceFile, identifier(id)?)?
            .ok_or_else(unavailable)?;
        if !objects::file_ok(view, id, &row)
            || row["uploadState"] != "ready"
            || wrong_cell(view, &row)
            || !row["checksumSha256"].is_null() && row["checksumSha256"] != asset["checksumSha256"]
        {
            return Err(unavailable());
        }
        if !protected && row["premium"] == true {
            return Err(access_issue(
                "This component has premium source-file protection. Use its offering or an approved preview.",
            ));
        }
    }
    Ok(())
}

fn binding(asset: &Value, role: &str, recipe: &Value, file: Value) -> Result<Value> {
    descriptor(&file)?;
    let id = identifier(text(&asset["assetId"])?)?;
    let mut row = json!({"id":id,"sourceAssetId":id,"sourceChecksum":asset["checksumSha256"],"kind":asset["kind"],"role":role,"recipe":recipe,"file":file});
    if let Some(id) = asset["metadata"]["sourceFileId"].as_str() {
        row["sourceFileId"] = json!(id);
    }
    for key in ["caption", "altText"] {
        copy(&asset["attachment"], key, &mut row);
    }
    Ok(row)
}

pub(super) fn component(
    view: &impl Editor,
    media: &impl Media,
    work: &Value,
    asset: &Value,
    protected: bool,
) -> Result<Value> {
    if asset["kind"] == "image" && !image(&asset["mimeType"]) {
        return Err(unsupported(
            "Use a verified JPEG, PNG, WebP or AVIF for native image delivery. Other originals remain available in Files & Media and supported platform publishing.",
        ));
    }
    if !matches!(asset["kind"].as_str(), Some("image" | "document")) {
        return Err(unsupported(
            "This deployment cannot serve this full media component. Use its connected platform publication or a prepared preview.",
        ));
    }
    source(view, asset, protected)?;
    let file = media.full_file(work, asset)?;
    if file["objectKey"] == asset["storage"]["objectKey"]
        && (file["checksumSha256"] != asset["checksumSha256"]
            || file["sizeBytes"] != asset["sizeBytes"]
            || file["mimeType"] != asset["mimeType"])
    {
        return Err(unavailable());
    }
    binding(
        asset,
        text(&asset["attachment"]["role"])?,
        &json!({"kind":"independent","regenerable":false}),
        file,
    )
}

pub(super) fn generated(
    view: &impl Editor,
    media: &impl Media,
    work: &Value,
    asset: &Value,
    recipe: &Value,
) -> Result<Value> {
    check(view, asset, text(&work["workId"])?)?;
    if asset["kind"] != "image" {
        return Err(unsupported(
            "Choose an exact text excerpt or upload a prepared preview for this component.",
        ));
    }
    source(view, asset, true)?;
    let file = media.generated(work, asset, recipe)?;
    if file["objectKey"] == asset["storage"]["objectKey"]
        || file["mimeType"] != "image/png"
        || !file["width"]
            .as_u64()
            .and_then(|w| w.checked_mul(file["height"].as_u64()?))
            .is_some_and(|n| (1..=100_000_000).contains(&n))
    {
        return Err(changed());
    }
    for (property, limit) in [("width", "maxWidth"), ("height", "maxHeight")] {
        if let Some(max) = recipe[limit].as_u64()
            && revision(&file[property])? > max
        {
            return Err(changed());
        }
    }
    binding(asset, "preview", recipe, file)
}

pub(super) fn upload(view: &impl Editor, media: &impl Media, object: &Value) -> Result<Value> {
    let id =
        identifier(object["sourceFileId"].as_str().unwrap_or_default()).map_err(|_| changed())?;
    let row = view.read(Record::SourceFile, id)?.ok_or_else(changed)?;
    if !objects::file_ok(view, id, &row)
        || row["uploadState"] != "ready"
        || row["premium"] == true
        || wrong_cell(view, &row)
        || !checksum(&object["checksum"])
        || !row["checksumSha256"].is_null() && row["checksumSha256"] != object["checksum"]
    {
        return Err(changed());
    }
    if !image(&row["mimeType"]) && row["mimeType"] != "application/pdf" {
        return Err(unsupported(
            "Native playback for this preview is unavailable. Keep it as a draft or publish through its supported connected platform.",
        ));
    }
    let file = media.uploaded(&row)?;
    if descriptor(&file).is_err()
        || file["objectKey"] != row["storageKey"]
        || file["checksumSha256"] != object["checksum"]
        || file["sizeBytes"] != row["sizeBytes"]
        || file["mimeType"] != row["mimeType"]
    {
        return Err(changed());
    }
    let id_in_draft = identifier(text(&object["id"])?)?;
    Ok(
        json!({"id":id_in_draft,"sourceFileId":id,"sourceChecksum":object["checksum"],
        "kind":if row["sourceKind"]=="image"{"image"}else{"document"},"role":"preview",
        "recipe":{"kind":"uploaded_prepared","regenerable":false},"file":file}),
    )
}
