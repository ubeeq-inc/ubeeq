//! Reproducible, private content representations. File evidence comes
//! from a trusted host. No call here creates an audience, release or grant.
use super::super::next_revision;
use super::{
    Editor, Error, Failure, Record, Result, Value, access, bound_target, conflict, error,
    fingerprint, get_current, identifier, invalid, json, list, objects, revision, scoped, text,
};
use serde::Serialize;
use std::collections::HashSet;

mod files;
mod preview;
pub(super) use preview::verified;
mod recipes;
mod stage;
pub use recipes::validate_recipe;
pub use stage::{Preparation, Step, start};

/// Reads must share the scoped and guarded snapshot used by the editor.
/// File descriptors may include additional private, host-specific receipt
/// fields. Neither file keys nor renderer output are client input.
pub trait Media {
    /// Complete current native publication binding for this Work, or
    /// verified absence. Include all full placements on a protected Work.
    fn native_binding(&self, work: &Value) -> Result<Option<Value>>;
    /// Return a verified existing representation under its exact digest.
    /// Check current file custody, visibility and preview policy on reuse.
    fn representation(&self, id: &str) -> Result<Option<Value>>;
    /// The verified original or selected native rendition. A rendition
    /// must be bound to this asset's checksum and the actual current policy.
    fn full_file(&self, work: &Value, asset: &Value) -> Result<Value>;
    /// Check the exact uploaded preview bytes and return their descriptor.
    fn uploaded(&self, source: &Value) -> Result<Value>;
    /// Return a verified, already stored private PNG for this source,
    /// recipe and Creator watermark, never an original as a fallback.
    fn generated(&self, work: &Value, asset: &Value, recipe: &Value) -> Result<Value>;
}

fn held(message: &'static str) -> Failure {
    error(409, "content_held", message)
}
fn unsupported(message: &'static str) -> Failure {
    error(409, "unsupported_operation", message)
}
fn access_issue(message: &'static str) -> Failure {
    error(409, "access_unresolved", message)
}
fn approved() -> Failure {
    held("The body refers to media outside the approved component set.")
}
fn stale() -> Failure {
    error(
        409,
        "revision_conflict",
        "A preview source changed. Refresh its content.",
    )
}
fn wrong_cell(view: &impl Editor, row: &Value) -> bool {
    row.get("cellId").is_some_and(|c| c != view.scope().cell)
}
pub(super) fn active(view: &impl Editor, work: &Value, id: &str) -> bool {
    scoped(view, work)
        && work["workId"] == id
        && !wrong_cell(view, work)
        && work["archivedAt"].is_null()
        && work["managementState"] != "archived"
        && !matches!(work["status"].as_str(), Some("deleted" | "archived"))
        && work["deletedAt"].is_null()
}
pub(super) fn preview_source(view: &impl Editor, target: &Value) -> Result<Value> {
    let id = identifier(text(&target["id"])?)?;
    let work = view
        .read(Record::Work, id)?
        .filter(|w| active(view, w, id) && w["revision"] == target["revision"])
        .ok_or_else(stale)?;
    revision(&target["revision"])?;
    Ok(work)
}

pub(super) fn reviewed_file(manifest: &Value, id: &str, file: &Value) -> Result<()> {
    preview::verified(manifest, id)?;
    files::descriptor(file)
}
fn finish(mut output: Value) -> Value {
    output["id"] = json!(fingerprint(&output));
    output
}
fn copy(from: &Value, field: &str, to: &mut Value) {
    if let Some(v) = from.get(field) {
        to[field] = v.clone();
    }
}

fn has_protected_placements(binding: &Value) -> Result<bool> {
    let valid_kind = |v: &Value| matches!(v["kind"].as_str(), Some("preview" | "full"));
    if binding["manifest"]["schemaVersion"] != 1 || !valid_kind(&binding["manifest"]) {
        return Err(conflict());
    }
    let Some(placements) = binding.get("placements") else {
        return Ok(false);
    };
    let rows = placements.as_object().ok_or_else(conflict)?;
    if !rows.values().all(valid_kind) {
        return Err(conflict());
    }
    Ok(binding["manifest"]["kind"] != "full" && rows.values().any(|p| p["kind"] == "full"))
}

/// Compute a private full manifest against the exact current Work. The
/// protected flag is a host policy decision. A full manifest alone never
/// authorizes delivery, including to the original caller.
pub fn full(
    view: &impl Editor,
    media: &impl Media,
    reference: &Value,
    protected: bool,
) -> Result<Value> {
    access(view, false)?;
    if reference["kind"] != "work" {
        return Err(Error::InvalidInput.into());
    }
    let id = identifier(text(&reference["id"])?)?;
    let work = view
        .read(Record::Work, id)?
        .filter(|w| active(view, w, id) && w["revision"] == reference["revision"])
        .ok_or_else(stale)?;
    revision(&reference["revision"])?;
    if !protected
        && let Some(binding) = media.native_binding(&work)?
        && has_protected_placements(&binding)?
    {
        return Err(access_issue(
            "This Work has protected full placements. Reuse its approved preview, or review a protected Collection/Volume offering; a new free reference cannot expose its original.",
        ));
    }
    let mut assets = vec![];
    let mut allowed = HashSet::new();
    for row in view.components(id)? {
        files::check(view, &row, id)?;
        if matches!(
            row["attachment"]["role"].as_str(),
            Some("source" | "preview")
        ) {
            continue;
        }
        let asset_id = identifier(text(&row["assetId"])?)?.to_owned();
        if !allowed.insert(asset_id) {
            return Err(conflict());
        }
        assets.push(files::component(view, media, &work, &row, protected)?);
    }
    let mut stack = vec![&work["body"]];
    while let Some(item) = stack.pop() {
        match item {
            Value::Object(fields) => {
                if let Some(key) = item["assetId"].as_str()
                    && !key.is_empty()
                    && !allowed.contains(key)
                {
                    return Err(approved());
                }
                stack.extend(fields.values());
            }
            Value::Array(rows) => stack.extend(rows),
            _ => (),
        }
    }
    if let Some(body) = work["body"].as_array()
        && super::blocks::references(body)
            .iter()
            .any(|id| !allowed.contains(*id))
    {
        return Err(approved());
    }
    let mut manifest = json!({"schemaVersion":1,"subject":{"kind":"work","id":id,"revision":work["revision"]},"kind":"full","assets":assets});
    copy(&work, "body", &mut manifest);
    if let Some(primary) = work.get("primaryAssetId") {
        manifest["primaryId"] = primary.clone();
    }
    Ok(finish(manifest))
}

#[derive(Debug, Serialize)]
pub struct Prepared {
    pub relationships: Vec<Value>,
    pub outputs: Vec<Value>,
}

/// Construct the selected previews in Work order with the same stable
/// relationship identifiers and canonical manifest hashes as the editor.
pub fn previews(
    view: &impl Editor,
    media: &impl Media,
    draft: &Value,
    recipes: &Value,
) -> Result<Prepared> {
    access(view, false)?;
    if !scoped(view, draft) || wrong_cell(view, draft) {
        return Err(Error::AccessDenied.into());
    }
    let mut output = Prepared {
        relationships: vec![],
        outputs: vec![],
    };
    if !recipes.is_null() && !recipes.is_object() {
        return Err(invalid("Choose a supported preview recipe."));
    }
    let mut targets = list(&draft["units"])?
        .iter()
        .filter(|u| u["kind"] == "work")
        .collect::<Vec<_>>();
    let entry = &draft["entry"]["target"];
    if entry["kind"] == "work" && !targets.iter().any(|t| t["id"] == entry["id"]) {
        targets.push(entry);
    }
    let mut seen = HashSet::new();
    for target in targets {
        let id = identifier(text(&target["id"])?)?;
        if !seen.insert(id) {
            return Err(conflict());
        }
        let work = preview_source(view, target)?;
        preview::append(view, media, draft, target, &work, &recipes[id], &mut output)?;
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_every_recipe_bound_before_processing() {
        for good in [
            json!({"kind":"image","maxWidth":1,"maxHeight":10000,"watermark":true,"blur":0.3}),
            json!({"kind":"text","start":0,"end":3}),
            json!({"kind":"time_range","startMs":1,"endMs":2}),
            json!({"kind":"independent","regenerable":false}),
            json!({"kind":"uploaded_prepared","regenerable":false}),
        ] {
            validate_recipe(&good).unwrap();
        }
        for bad in [
            json!({"kind":"image","blur":-0.1,"watermark":false}),
            json!({"kind":"image","blur":101,"watermark":false}),
            json!({"kind":"image","watermark":true,"maxWidth":0}),
            json!({"kind":"image","maxHeight":100}),
            json!({"kind":"text","start":5,"end":9007199254740992_u64}),
            json!({"kind":"time_range","startMs":0,"endMs":2,"maxHeight":10.5}),
            json!({"kind":"uploaded_prepared"}),
            json!({"kind":"unsupported"}),
        ] {
            assert_eq!(validate_recipe(&bad).unwrap_err().code, "invalid_input");
        }
    }

    #[test]
    fn excerpt_uses_utf16_indices_and_does_not_split_a_surrogate_pair() {
        let work = json!({"body":[{"text":"a🌧"},{"quote":"b"}]});
        let select = |start: u64, end: u64| {
            recipes::excerpt(&work, "excerpt", &json!({"start":start,"end":end}))
        };
        assert_eq!(select(1, 5).unwrap()["text"], "🌧\nb");
        assert!(select(1, 2).is_err());
        assert!(select(2, 4).is_err());
        assert!(select(1, 6).is_err());
    }

    #[test]
    fn refuses_modified_or_rekeyed_manifests() {
        let mut row =
            finish(json!({"schemaVersion":1,"kind":"preview","body":[{"text":"reviewed"}]}));
        let id = row["id"].as_str().unwrap().to_owned();
        preview::verified(&row, &id).unwrap();
        assert!(preview::verified(&row, "other").is_err());
        row["body"][0]["text"] = json!("extra");
        assert!(preview::verified(&row, &id).is_err());
        let next = finish(json!({"schemaVersion":2,"kind":"preview"}));
        assert!(preview::verified(&next, next["id"].as_str().unwrap()).is_err());
    }

    #[test]
    fn rejects_unverifiable_private_file_descriptors() {
        let file = json!({"objectKey":"private/asset","filename":"image.png","mimeType":"image/png","checksumSha256":"a".repeat(64),"sizeBytes":105});
        files::descriptor(&file).unwrap();
        for (key, v) in [
            ("checksumSha256", json!("x".repeat(64))),
            ("sizeBytes", json!(0)),
            ("filename", json!("a\n")),
            ("objectKey", json!("")),
            ("mimeType", Value::Null),
        ] {
            let mut row = file.clone();
            row[key] = v;
            assert!(files::descriptor(&row).is_err());
        }
    }

    #[test]
    fn protected_placements_cannot_be_opened_by_an_unknown_binding() {
        let mut row = json!({"manifest":{"schemaVersion":1,"kind":"preview"},"placements":{"one":{"kind":"preview"},"two":{"kind":"full"}}});
        assert!(has_protected_placements(&row).unwrap());
        row["manifest"]["kind"] = json!("full");
        assert!(!has_protected_placements(&row).unwrap());
        row["placements"]["one"]["kind"] = json!("unknown");
        assert!(has_protected_placements(&row).is_err());
        assert!(
            has_protected_placements(&json!({"manifest":{"schemaVersion":2,"kind":"full"}}))
                .is_err()
        );
    }
}
