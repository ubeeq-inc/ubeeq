//! Accept a versioned draft save or retain incomplete preparation work.
//! Each accepted save has one immutable input in the existing operation
//! record and receipt. The host must commit these with the draft and audit
//! before attempting any child. Acceptance is not a completed save.
use super::*;
use std::collections::BTreeSet;
mod assembly;
mod attachments;
mod children;
mod collection;
mod complete;
pub use assembly::{WorkInput, WorkUpdate};
pub use attachments::Attachment;
pub use children::{Assembled, Child, ChildPlan, Step};
pub use collection::Organization;
pub use complete::{Completion, resume};

#[derive(Debug)]
pub struct Save<'a>(Edit<'a>);

/// Remains private to the host. Never return operation records to a client.
#[derive(Debug, PartialEq)]
pub struct SaveUpdate {
    pub draft: Value,
    pub receipt: Value,
    /// Insert once on acceptance. An incomplete draft has no operation.
    pub operation: Option<Value>,
}

#[derive(Debug, PartialEq)]
pub struct SavePlan {
    pub decision: Decision,
    /// A replay produces no writes at this stage.
    pub update: Option<SaveUpdate>,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    /// The projected incomplete draft is the final response.
    Incomplete(Value),
    /// Only the pending save may continue from this immutable operation.
    Accepted(Accepted),
}

#[derive(Debug, PartialEq)]
pub struct Accepted {
    operation: Value,
}

impl Accepted {
    pub fn operation_id(&self) -> &str {
        self.operation["id"].as_str().expect("validated operation")
    }

    pub fn snapshot(&self) -> &Value {
        &self.operation["draft"]
    }
}

fn manager(row: &Value, can_manage: bool) -> Result<()> {
    if row["arrangement"] == "collection" && !can_manage {
        return Err(Error {
            status: 403,
            code: "access_denied",
            message: "Collection creation requires a Manager or administrator.",
        });
    }
    Ok(())
}

fn check_originals(row: &Value) -> Result<()> {
    if !row["entry"]["target"].is_null() {
        return Ok(());
    }
    let objects = row["objects"].as_array().ok_or_else(damaged)?;
    let originals = objects.iter().filter(|o| o["role"] == "original");
    let count = originals.clone().count();
    if count == 0 {
        return Err(Error {
            status: 400,
            code: "missing_original",
            message: "Select full content, or explicitly use promotional content as a standalone Work.",
        });
    }
    if row["arrangement"] == "work"
        && count > 1
        && originals.clone().any(|o| !o["existingWork"].is_null())
    {
        return Err(Error {
            status: 409,
            code: "unsupported_operation",
            message: "Existing Works retain their identities. Choose a Collection or Separate Works for these items.",
        });
    }
    Ok(())
}

fn apply_defaults(
    scope: Scope<'_>,
    row: &mut Value,
    presets: &[Value],
    defaults: &Value,
) -> Result<()> {
    if !defaults.is_object() {
        return Err(damaged());
    }
    if row["preset"].is_null() && fingerprint(&row["settings"]) == fingerprint(defaults) {
        // Saving uses the original intake media. Only an explicit preset
        // application looks up previously assembled Works or a preview origin.
        let media = apply::original_media(row)?.unwrap_or("any");
        let preview = row["objects"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .any(|o| o["role"] == "preview");
        if let Some(choice) = apply::choose(scope, row, presets, None, media, None)? {
            apply::install(row, choice, preview)?;
        }
    }
    if row["entry"]["target"].is_null() && row["arrangement"] == "collection" {
        let originals = row["objects"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .filter(|o| o["role"] == "original");
        let photos =
            originals.clone().next().is_some() && originals.clone().all(|o| o["media"] == "image");
        let structure = &row["settings"]["structure"];
        let kind = structure["collectionType"]
            .as_str()
            .unwrap_or(if photos { "gallery" } else { "collection" })
            .to_owned();
        let cover = structure["cover"]
            .as_str()
            .unwrap_or("first_eligible_image")
            .to_owned();
        if !row["settings"].is_object() {
            return Err(damaged());
        }
        row["collectionType"] = json!(kind);
        row["settings"]["structure"] =
            json!({"collectionType":kind,"order":"intake","cover":cover});
    }
    Ok(())
}

impl<'a> Save<'a> {
    pub fn parse(id: &'a str, body: &'a Value) -> Result<Self> {
        let mut identity = json!({"action":"save-draft","id":id});
        if let Some(rev) = body.get("expectedRevision") {
            identity["expectedRevision"] = rev.clone()
        }
        Edit::parse(id, body, identity).map(Self)
    }

    pub fn operation_id(&self) -> &str {
        self.0.operation
    }

    pub fn workflow_id(&self) -> &str {
        self.0.id
    }

    /// Resolve before a new save only. A receipt bypasses default selection
    /// and draft revalidation, but never the host's live authorization.
    pub fn dependencies(
        &self,
        scope: Scope<'_>,
        row: &Value,
        can_manage: bool,
    ) -> Result<BTreeSet<Unit>> {
        self.0.editable(scope, Some(row))?;
        row["units"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .map(|reference| references::requested_target(reference, can_manage))
            .collect()
    }

    fn replay(&self, scope: Scope<'_>, receipt: &Value, can_manage: bool) -> Result<SavePlan> {
        if receipt["digest"] != self.0.digest {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        let result = &receipt["result"];
        let draft = &result["draft"];
        let decision = match result["state"].as_str() {
            Some("saved_incomplete") => {
                let plan = self
                    .0
                    .replay_result(scope, receipt, draft, |r| r["state"] == "draft")?;
                manager(draft, can_manage)?;
                Decision::Incomplete(plan.response)
            }
            Some("accepted") => {
                if result["id"] != self.0.operation
                    || result["createdAt"].as_str().is_none_or(str::is_empty)
                    || receipt["createdAt"].as_str().is_none_or(str::is_empty)
                    || !scope.owns_draft(draft)
                    || draft["id"] != self.0.id
                    || draft["schemaVersion"] != 1
                    || draft["state"] != "draft"
                    || draft["revision"] != self.0.expected.ok_or_else(damaged)?
                {
                    return Err(damaged());
                }
                manager(draft, can_manage)?;
                // Validate the same fields as the first save. A previous review
                // is inert and stays only in the private immutable snapshot.
                let mut active = draft.clone();
                active.as_object_mut().ok_or_else(damaged)?.remove("review");
                crate::projection::draft(&active)?;
                for reference in draft["units"].as_array().ok_or_else(damaged)? {
                    references::requested_target(reference, can_manage)?;
                }
                if !readiness::ready(draft).map_err(|_| damaged())? {
                    return Err(damaged());
                }
                check_originals(draft)?;
                Decision::Accepted(Accepted {
                    operation: result.clone(),
                })
            }
            _ => return Err(damaged()),
        };
        Ok(SavePlan {
            decision,
            update: None,
        })
    }

    /// Guard the observed draft and Creator partition generation (including
    /// presets and unit revisions) along with role, scope and hold checks.
    /// The insert conditions must reject pre-existing operations or receipts.
    pub fn plan(
        &self,
        scope: Scope<'_>,
        state: State<'_>,
        references: &References,
        default_settings: &Value,
        now: &str,
    ) -> Result<SavePlan> {
        let can_manage = references.can_manage_collections;
        if let Some(receipt) = state.receipt {
            return self.replay(scope, receipt, can_manage);
        }
        let rev = self.0.editable(scope, state.draft)?;
        let mut row = state.draft.ok_or_else(missing)?.clone();
        for reference in row["units"].as_array().ok_or_else(damaged)? {
            references.check(scope, reference)?;
        }
        apply_defaults(scope, &mut row, state.presets, default_settings)?;
        let ready = readiness::ready(&row)?;
        manager(&row, can_manage)?;
        let operation = if ready {
            check_originals(&row)?;
            let op = json!({"id":self.0.operation,"state":"accepted","draft":row,"createdAt":now});
            row["state"] = json!("accepted");
            Some(op)
        } else {
            None
        };
        let saved = self.0.save(row, now, rev)?;
        let Update { draft, mut receipt } = saved.update.ok_or_else(damaged)?;
        let decision = if let Some(op) = &operation {
            receipt["result"] = op.clone();
            Decision::Accepted(Accepted {
                operation: op.clone(),
            })
        } else {
            receipt["result"] = json!({"state":"saved_incomplete","draft":draft});
            Decision::Incomplete(saved.response)
        };
        Ok(SavePlan {
            decision,
            update: Some(SaveUpdate {
                draft,
                receipt,
                operation,
            }),
        })
    }
}
