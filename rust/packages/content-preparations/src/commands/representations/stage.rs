use super::super::Edit;
use super::{
    Editor, Error, Media, Prepared, Result, Value, access, bound_target, conflict, error,
    fingerprint, get_current, identifier, json, list, next_revision, previews, revision, scoped,
    text, wrong_cell,
};
use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// An immutable attempt. Re-evaluate every storage and authorization
/// dependency at each step, including previously stored representation IDs.
#[derive(Debug)]
#[must_use]
pub struct Preparation {
    identity: [String; 4],
    id: String,
    revision: u64,
    draft_hash: String,
    recipes: Value,
}
#[derive(Debug, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
#[must_use]
pub enum Step {
    /// Insert only if absent under the complete manifest digest. Then
    /// re-enter using the same intent on a fresh snapshot.
    Store { representation: Value },
    /// Commit the draft and optional gallery operation in one transaction
    /// with the entire read set. Only this step completes the request.
    Apply {
        draft: Value,
        organization: Option<Value>,
    },
}
fn identity(view: &impl Editor) -> [String; 4] {
    let scope = view.scope();
    [scope.tenant, scope.creator, scope.cell, view.actor()].map(str::to_owned)
}
pub fn start(view: &impl Editor, edit: Edit<'_>, recipes: &Value) -> Result<Preparation> {
    access(view, false)?;
    let d = get_current(view, edit.id)?;
    if wrong_cell(view, &d) {
        return Err(Error::AccessDenied.into());
    }
    if d["state"] != "draft"
        || revision(&d["revision"])? != edit.expected_revision
        || list(&d["units"])?.is_empty()
    {
        return Err(error(
            409,
            "revision_conflict",
            "Save the current content unit before preparing previews.",
        ));
    }
    Ok(Preparation {
        identity: identity(view),
        id: edit.id.to_owned(),
        revision: edit.expected_revision,
        draft_hash: fingerprint(&d),
        recipes: recipes.clone(),
    })
}

fn gallery(
    view: &impl Editor,
    draft: &mut Value,
    prepared: &Prepared,
    at: &str,
) -> Result<(Option<String>, Option<Value>)> {
    let Some(full) = list(&draft["units"])?
        .iter()
        .find(|u| u["kind"] == "collection" && draft["settings"]["access"] == "premium")
        .cloned()
    else {
        return Ok((None, None));
    };
    if wrong_cell(view, &bound_target(view, &full)?) {
        return Err(Error::AccessDenied.into());
    }
    let id = if let Some(current) = list(&draft["previews"])?
        .iter()
        .find_map(|r| r["previewCollectionId"].as_str())
    {
        identifier(current)?.to_owned()
    } else {
        fingerprint(&json!([draft["id"], "preview-gallery"]))[..40].to_owned()
    };
    if full["id"] == id {
        return Err(conflict());
    }
    let existing = view.read(super::Record::Collection, &id)?;
    if let Some(row) = &existing
        && (!scoped(view, row)
            || wrong_cell(view, row)
            || !row["deletedAt"].is_null()
            || !row["archivedAt"].is_null()
            || row["managementState"] == "archived"
            || row["collectionId"] != id
            || !row["relationships"]["premiumCollectionIds"]
                .as_array()
                .is_some_and(|p| p.contains(&full["id"])))
    {
        return Err(error(
            409,
            "preview_missing",
            "The linked Preview Gallery belongs to another content unit.",
        ));
    }
    let slug = format!("preview-{}", &id[..id.len().min(12)]);
    let mut collection = existing.unwrap_or_else(|| {
        json!({
            "tenantId":view.scope().tenant,"creatorId":view.scope().creator,"collectionId":id,
            "status":"draft","visibility":"private","slug":slug,"slugHistory":[slug],
            "revision":0,"createdAt":at
        })
    });
    let old = revision(&collection["revision"])?;
    let update = if collection["status"] == "published" {
        None
    } else {
        if collection["status"] != "draft" || !collection["deletedAt"].is_null() {
            return Err(conflict());
        }
        collection["title"] = json!(format!("{} — Preview", text(&draft["title"])?));
        collection["type"] = json!("gallery");
        collection["category"] = json!("free_preview");
        collection["relationships"] =
            json!({"premiumCollectionIds":[full["id"]],"relatedCollectionIds":[]});
        collection["revision"] = json!(next_revision(&collection["revision"])?);
        collection["updatedAt"] = json!(at);
        let mut state = view.organization()?;
        if wrong_cell(view, &state)
            || state
                .get("tenantId")
                .is_some_and(|v| v != view.scope().tenant)
            || state
                .get("creatorId")
                .is_some_and(|v| v != view.scope().creator)
        {
            return Err(Error::AccessDenied.into());
        }
        let expected = revision(&state["revision"])?;
        state["revision"] = json!(next_revision(&state["revision"])?);
        let members=prepared.outputs.iter().enumerate().map(|(position,output)|json!({
            "collectionId":id,"workId":output["subject"]["id"],"representationId":output["id"],"position":position,"addedAt":at
        })).collect::<Vec<_>>();
        Some(
            json!({"tenantId":view.scope().tenant,"creatorId":view.scope().creator,"expectedRevision":expected,
            "state":state,"collection":collection,"expectedCollectionRevision":old,"members":members}),
        )
    };
    let units = draft["units"].as_array_mut().ok_or(Error::InvalidInput)?;
    units.retain(|v| v["id"] != id);
    units.push(json!({"kind":"collection","id":id,"revision":collection["revision"]}));
    Ok((Some(id), update))
}

impl Preparation {
    /// Prepare manifests and commit one exact output per call. A new
    /// invocation can safely restart from the same revision and recipes.
    pub fn next(&self, view: &impl Editor, media: &impl Media, at: &str) -> Result<Step> {
        access(view, false)?;
        if self.identity != identity(view) {
            return Err(Error::AccessDenied.into());
        }
        let mut d = get_current(view, &self.id)?;
        if d["revision"] != self.revision
            || d["state"] != "draft"
            || fingerprint(&d) != self.draft_hash
        {
            return Err(error(
                409,
                "revision_conflict",
                "The preparation changed while preview processing completed.",
            ));
        }
        OffsetDateTime::parse(at, &Rfc3339).map_err(|_| Error::InvalidInput)?;
        let prepared = previews(view, media, &d, &self.recipes)?;
        if prepared.outputs.is_empty() {
            return Err(error(
                409,
                "preview_missing",
                "Upload and map prepared previews, or choose a supported generated image/text recipe.",
            ));
        }
        for output in &prepared.outputs {
            bound_target(view, &output["subject"])?;
            match media.representation(text(&output["id"])?)? {
                None => {
                    return Ok(Step::Store {
                        representation: output.clone(),
                    });
                }
                Some(saved) if &saved == output => {}
                _ => return Err(conflict()),
            }
        }
        let (gallery, organization) = gallery(view, &mut d, &prepared, at)?;
        let mut relationships = prepared.relationships;
        for item in &mut relationships {
            if let Some(id) = &gallery {
                item["previewCollectionId"] = json!(id);
            } else {
                item.as_object_mut()
                    .ok_or_else(conflict)?
                    .remove("previewCollectionId");
            }
        }
        d["previews"] = Value::Array(relationships);
        d["revision"] = json!(next_revision(&d["revision"])?);
        d["updatedAt"] = json!(at);
        d.as_object_mut().ok_or_else(conflict)?.remove("review");
        view.validate(&d)?;
        if serde_json::to_vec(&d)
            .map_err(|_| Error::InvalidInput)?
            .len()
            > 180000
        {
            return Err(super::invalid(
                "This preparation is too large. Split it into smaller batches.",
            ));
        }
        Ok(Step::Apply {
            draft: d,
            organization,
        })
    }
}
