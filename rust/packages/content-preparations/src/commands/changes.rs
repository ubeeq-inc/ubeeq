//! Apply a reviewed edit without invoking a publisher. All effects, the
//! next draft and its receipt belong to one conditional transaction.
use super::super::next_revision;
use super::{
    Catalogue, Edit, Editor, Effect, Error, Failure, Record, Result, Transaction, Value, access,
    blockers, bound_target, conflict, editable, error, fingerprint, identifier, invalid, json,
    list, manager, objects, persist, revision, scoped, text,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

mod collection;
pub(super) use collection::collation;
#[cfg(test)]
mod tests;
mod work;

/// Attach and detach only affect links. Removing a link is never evidence
/// that a stored asset, usage record or remote publication was removed.
#[derive(Debug, Serialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Change {
    CreateAsset { asset: Value },
    Attach { attachment: Value },
    Detach { work_id: String, asset_id: String },
    ReviseWork { work: Value, previous_revision: u64 },
    Organize { input: Value },
}

/// Apply the canonical edits in order, then the draft and receipt, with
/// the same authority, scope, source-custody and revision preconditions.
/// None of these effects may escape on conflict.
#[derive(Debug, Serialize)]
#[must_use]
pub struct Applied {
    pub canonical: Vec<Change>,
    pub transaction: Transaction,
}

fn stale() -> Failure {
    error(
        409,
        "review_stale",
        "Review the current content changes before applying them.",
    )
}
fn held(message: &'static str) -> Failure {
    error(409, "content_held", message)
}
fn time(at: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(at, &Rfc3339).map_err(|_| Error::InvalidInput.into())
}

fn reviewed(d: &mut Value, review_id: &str, digest: &str, at: &str) -> Result<()> {
    let review = d
        .as_object_mut()
        .ok_or_else(stale)?
        .remove("review")
        .ok_or_else(stale)?;
    if !d["changes"].is_object()
        || review_id.is_empty()
        || review["id"] != review_id
        || review["workflowRevision"] != d["revision"]
        || review["fingerprint"] != digest
        || !review["blockers"].as_array().is_some_and(Vec::is_empty)
        || time(review["expiresAt"].as_str().unwrap_or_default()).map_err(|_| stale())? <= time(at)?
        || fingerprint(d) != digest
        || !blockers(d)?.is_empty()
    {
        return Err(stale());
    }
    Ok(())
}

fn order(v: &Value) -> Result<Vec<String>> {
    let items = list(v)?;
    if items.len() > 250 {
        return Err(invalid("Choose up to 250 intake objects."));
    }
    let mut seen = HashSet::new();
    let mut ids = vec![];
    for item in items {
        let id = identifier(text(item)?)?;
        if !seen.insert(id) {
            return Err(conflict());
        }
        ids.push(id.to_owned());
    }
    Ok(ids)
}

fn replay(view: &impl Editor, edit: Edit<'_>, saved: &Value, operation: &str) -> Result<()> {
    if saved["id"] != edit.id
        || saved["revision"].as_u64() != edit.expected_revision.checked_add(1)
        || !scoped(view, saved)
        || saved["state"] != "draft"
        || saved["changes"]["state"] != "applied"
        || saved["operationIds"]
            .as_array()
            .and_then(|a| a.last())
            .is_none_or(|id| id != operation)
        || !saved["review"].is_null()
    {
        return Err(conflict());
    }
    match saved["changes"]["target"]["kind"].as_str() {
        Some("collection") => manager(view, false),
        Some("work") => Ok(()),
        _ => Err(conflict()),
    }
}

pub fn apply(
    view: &impl Catalogue,
    edit: Edit<'_>,
    operation: &str,
    review_id: &str,
    expected_digest: &str,
    at: &str,
) -> Result<Applied> {
    access(view, false)?;
    identifier(operation).map_err(|_| invalid("Use a stable operation identity."))?;
    identifier(edit.id)?;
    let digest = fingerprint(
        &json!({"action":"apply-changes","id":edit.id,"expectedRevision":edit.expected_revision,
        "reviewId":review_id,"fingerprint":expected_digest}),
    );
    if let Some(receipt) = view.read(Record::Receipt, operation)? {
        if receipt["digest"] != digest {
            return Err(error(
                409,
                "revision_conflict",
                "This operation identity was used with different content.",
            ));
        }
        let saved = &receipt["result"];
        replay(view, edit, saved, operation)?;
        return Ok(Applied {
            canonical: vec![],
            transaction: Transaction {
                result: saved.clone(),
                writes: vec![],
            },
        });
    }
    let mut draft = editable(view, edit)?;
    reviewed(&mut draft, review_id, expected_digest, at)?;
    let changes = draft["changes"].clone();
    let reference = &changes["target"];
    let mut target = bound_target(view, reference)?;
    let is_work = reference["kind"] == "work";
    let id = identifier(text(&reference["id"])?)?;
    if draft["hierarchy"]["state"] == "draft"
        && (is_work || draft["settings"]["structure"]["collectionType"] != "volume")
    {
        return Err(error(
            409,
            "hierarchy_required",
            "Only a Volume can include child groupings.",
        ));
    }
    let ordered = order(&changes["orderedIds"])?;
    let additions = order(&changes["additions"])?
        .into_iter()
        .filter(|item| ordered.contains(item))
        .collect::<Vec<_>>();
    let updated =
        json!({"kind":reference["kind"],"id":id,"revision":next_revision(&reference["revision"])?});
    target["revision"] = updated["revision"].clone();
    target["updatedAt"] = json!(at);
    target["title"] = draft["title"].clone();
    let mut canonical = vec![];
    let mut units = list(&draft["units"])?.to_vec();
    units.retain(|r| {
        r["id"] != id
            && (is_work || r["kind"] != "work" || ordered.iter().any(|work| r["id"] == *work))
    });
    units.insert(0, updated.clone());
    let final_order = if is_work {
        draft["releaseScope"] = json!({"workIds":[id],"componentIds":additions});
        work::revise(view, &mut draft, target, &ordered, &mut canonical)?
    } else {
        draft["releaseScope"] = json!({"workIds":additions});
        collection::organize(
            view,
            &mut draft,
            target,
            &ordered,
            &mut units,
            &mut canonical,
        )?;
        ordered
    };
    if !draft["entry"].is_object() {
        return Err(conflict());
    }
    draft["units"] = Value::Array(units);
    draft["entry"]["target"] = updated.clone();
    draft["changes"] = json!({"id":text(&changes["id"])?,"target":updated,"orderedIds":final_order,
        "additions":[],"replacements":[],"state":"applied"});
    let mut writes = vec![];
    persist(view, &mut draft, operation, at, &mut writes)?;
    writes.push(Effect::InsertReceipt {
        id: operation.to_owned(),
        value: json!({"digest":digest,"createdAt":at,"result":draft}),
    });
    Ok(Applied {
        canonical,
        transaction: Transaction {
            result: draft,
            writes,
        },
    })
}
