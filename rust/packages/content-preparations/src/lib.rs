//! Resume a single accepted private draft, one conditional transaction at a time.
//!
//! No provider calls or new acceptance decisions. Every call starts from the
//! original save receipt and replays committed child evidence. See README.md
//! for the host's transaction, validation and authority requirements.
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use ubeeq_runtime_contracts::identity::fingerprint;

mod assemble;
pub mod commands;
mod discovery;
pub use discovery::{Candidate, candidates};
mod finish;
mod progress;
mod validation;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    AccessDenied,
    NotFound,
    InvalidInput,
    RevisionConflict,
    ContentHeld,
    UnsupportedOperation,
    Unavailable,
}
use Error::{InvalidInput, RevisionConflict};
pub type Result<T> = std::result::Result<T, Error>;

/// Obtained from a trusted regional binding. Never derive these fields from
/// an incoming request, a claim on a queue message or the draft being read.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub cell: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Draft,
    Operation,
    Receipt,
    Work,
    Collection,
    SourceFile,
}

/// A consistent, conditional read set for a single step. All reads must be
/// bound to scope(), including read misses. Return Unavailable on uncertain
/// reads. The authorization check must include active lifecycle, current
/// membership and, when required, collection management permission.
pub trait View {
    fn scope(&self) -> Scope<'_>;
    fn authorize(&self, saved_actor: &str, manage_collections: bool) -> Result<()>;
    fn read(&self, kind: Record, id: &str) -> Result<Option<Value>>;
    fn validate(&self, draft: &Value) -> Result<()>;
    fn require_available_slug(&self, work_id: &str, slug: &str) -> Result<()>;
    fn assets(&self, work_id: &str) -> Result<Vec<Value>>;
    fn organization(&self) -> Result<Value>;
    /// Project the same product metadata as the accepting host. Pure, with no
    /// persistent effects. Reject an unsupported projection.
    fn metadata(&self, work: &Value, settings: &Value) -> Result<Value>;
}

/// Apply these operations in order under the original transaction. The host
/// must reject conflicts on the complete read set and every write precondition.
/// A receipt and its Work, attachments and progress must commit together.
#[derive(Debug, Serialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Write {
    CreateWork {
        work: Value,
    },
    ReviseWork {
        work: Value,
        previous_revision: u64,
    },
    Attach {
        work: Value,
        previous_revision: u64,
        asset: Value,
        attachment: Value,
    },
    RecordImageCompatibility {
        work: Value,
        asset: Value,
        actor_id: String,
    },
    Organize {
        input: Value,
    },
    PutDraft {
        value: Value,
    },
    CompleteOperation {
        value: Value,
    },
    InsertReceipt {
        id: String,
        value: Value,
    },
}

#[must_use = "commit the complete conditional step or discard every write"]
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub finished: bool,
    pub writes: Vec<Write>,
}

fn text(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or(InvalidInput)
}
fn identifier(v: &str) -> Result<&str> {
    if !(1..=100).contains(&v.len())
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(InvalidInput);
    }
    Ok(v)
}
fn list(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(InvalidInput)
}
fn revision(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(InvalidInput)
}
fn next_revision(v: &Value) -> Result<u64> {
    revision(v)?
        .checked_add(1)
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(InvalidInput)
}
fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(RevisionConflict) }
}
fn scoped(view: &impl View, row: &Value) -> bool {
    let scope = view.scope();
    row["tenantId"] == scope.tenant && row["creatorId"] == scope.creator
}
fn target(view: &impl View, reference: &Value) -> Result<Value> {
    let (kind, key) = match text(&reference["kind"])? {
        "work" => (Record::Work, "workId"),
        "collection" => (Record::Collection, "collectionId"),
        _ => return Err(InvalidInput),
    };
    let id = identifier(text(&reference["id"])?)?;
    let row = view.read(kind, id)?.ok_or(Error::NotFound)?;
    if !scoped(view, &row)
        || row[key] != id
        || matches!(row["status"].as_str(), Some("archived" | "deleted"))
        || !row["deletedAt"].is_null()
        || !row["archivedAt"].is_null()
        || row["managementState"] == "archived"
    {
        return Err(Error::NotFound);
    }
    require(
        revision(&reference["revision"])?
            == revision(row.get("revision").unwrap_or(&Value::from(0)))?,
    )?;
    Ok(row)
}

fn receipt(writes: &mut Vec<Write>, id: String, digest: String, result: Option<Value>, at: &str) {
    let mut value = json!({"digest":digest,"createdAt":at});
    if let Some(result) = result {
        value["result"] = result;
    }
    writes.push(Write::InsertReceipt { id, value });
}

/// Check an accepted save, recover one unfinished child or finalize the
/// private draft. A completed replay produces an empty write set. Reload the
/// original records in a new transaction after any ambiguous commit.
pub fn next(view: &impl View, draft_id: &str, operation_id: &str, at: &str) -> Result<Step> {
    let scope = view.scope();
    identifier(scope.creator)?;
    identifier(draft_id)?;
    identifier(operation_id)?;
    if scope.tenant.trim().is_empty() || scope.cell.trim().is_empty() {
        return Err(InvalidInput);
    }
    time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
        .map_err(|_| InvalidInput)?;
    let current = view.read(Record::Draft, draft_id)?.ok_or(Error::NotFound)?;
    if !scoped(view, &current) || current["id"] != draft_id {
        return Err(Error::NotFound);
    }
    let operation = view
        .read(Record::Operation, operation_id)?
        .ok_or(RevisionConflict)?;
    let snapshot = &operation["draft"];
    require(
        operation["id"] == operation_id
            && scoped(view, snapshot)
            && snapshot["id"] == draft_id
            && current["actorId"] == snapshot["actorId"]
            && snapshot["schemaVersion"] == 1,
    )?;
    let objects = list(&snapshot["objects"])?;
    if objects.len() > 250
        || !matches!(
            snapshot["arrangement"].as_str(),
            Some("work" | "collection" | "separate_works")
        )
    {
        return Err(InvalidInput);
    }
    for item in objects {
        let id = text(&item["id"])?;
        if id == "complete" {
            return Err(InvalidInput);
        }
    }
    view.authorize(
        text(&snapshot["actorId"])?,
        snapshot["arrangement"] == "collection"
            || snapshot["entry"]["target"]["kind"] == "collection"
            || objects
                .iter()
                .any(|o| o["role"] == "original" && !o["existingCollection"].is_null()),
    )?;
    let accepted = view
        .read(Record::Receipt, operation_id)?
        .ok_or(RevisionConflict)?;
    let digest = fingerprint(
        &json!({"action":"save-draft","id":draft_id,"expectedRevision":revision(&snapshot["revision"])?}),
    );
    let mut expected = operation.clone();
    expected["state"] = json!("accepted");
    expected
        .as_object_mut()
        .ok_or(InvalidInput)?
        .remove("completedAt");
    require(accepted["digest"] == digest && accepted["result"] == expected)?;
    let completion = fingerprint(&json!([operation_id, "complete"]));
    let digest = fingerprint(&json!({"action":"complete-draft","operationId":operation_id}));
    if let Some(done) = view.read(Record::Receipt, &completion)? {
        require(
            operation["state"] == "completed"
                && current["state"] == "draft"
                && done["digest"] == digest
                && done["result"] == current,
        )?;
        return Ok(Step {
            finished: true,
            writes: vec![],
        });
    }
    require(
        operation["state"] == "accepted"
            && current["state"] == "accepted"
            && operation.get("completedAt").is_none(),
    )?;
    validation::draft(snapshot)?;
    view.validate(snapshot)?;
    let mut writes = Vec::new();
    let replay = progress::reconstruct(view, &current, snapshot, operation_id)?;
    if let Some(child) = replay.pending {
        child.execute(view, snapshot, current, &mut writes, at)?;
        return Ok(Step {
            finished: false,
            writes,
        });
    }
    let draft = finish::complete(
        view,
        snapshot,
        current,
        replay.ids,
        &completion,
        at,
        &mut writes,
    )?;
    let mut op = operation;
    op["state"] = json!("completed");
    op["completedAt"] = json!(at);
    writes.push(Write::CompleteOperation { value: op });
    writes.push(Write::PutDraft {
        value: draft.clone(),
    });
    receipt(&mut writes, completion, digest, Some(draft), at);
    Ok(Step {
        finished: true,
        writes,
    })
}
