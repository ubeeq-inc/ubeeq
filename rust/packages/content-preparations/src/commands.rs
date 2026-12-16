//! Private draft commands. Every result depends on the trusted Editor and
//! the same guarded read set as recovery. A caller must commit all the writes
//! atomically before returning the result or scheduling an accepted save.
use super::{
    Error, Record, Value, View, fingerprint, identifier, json, list, progress, revision, scoped,
    target, text, validation,
};
use serde::Serialize;

pub mod announcement;
pub mod archive;
mod begin;
pub mod changes;
pub mod http;
pub mod participation;
mod presets;
pub mod release;
pub mod representations;
pub mod review_media;
pub use presets::{Preset, Setups, preset, presets, versions};
mod blocks;
mod choices;
mod objects;
mod read;
mod revise;
pub use begin::Context;
pub use choices::{blockers, inference};
pub use objects::Inspection;
pub use read::{Catalogue, collection_choices, contents, detail, standalone_images, suggestions};

/// Bind one authenticated request, independently of the draft's original
/// actor. Every method reads current data for this tenant, Creator and cell.
pub trait Editor: View {
    fn actor(&self) -> &str;
    fn context(&self, reference: &Value) -> super::Result<Context>;
    /// Canonical assets with a verified attachment, ordered by position.
    fn components(&self, work_id: &str) -> super::Result<Vec<Value>>;
    fn asset(&self, asset_id: &str) -> super::Result<Option<Value>>;
    fn inspection(&self, file_id: &str) -> super::Result<Option<Inspection>>;
    /// Pure plan for a new, private source. Validate size, type, checksum,
    /// publishing Work ownership and custody. Never issue a descriptor here.
    fn prepare_upload(&self, file_id: &str, input: &Value, at: &str) -> super::Result<Value>;
    fn default_settings(&self) -> super::Result<Value>;
    /// Include the current version of each preset in the scope. Fence the
    /// selection, including absence of a matching default.
    fn presets(&self) -> super::Result<Vec<Value>>;
}

/// A command ID is stable across attempts. Request digests match the existing
/// receipt format, including the observed revision and the exact input.
#[derive(Clone, Copy)]
pub struct Edit<'a> {
    pub id: &'a str,
    pub expected_revision: u64,
}

#[derive(Clone, Copy)]
pub enum Action<'a> {
    /// Use a fresh server-generated identifier. Replays reuse the first one.
    Begin {
        new_id: &'a str,
        entry: &'a Value,
    },
    Revise(Edit<'a>, &'a Value),
    Object(Edit<'a>, &'a Value),
    StageUpload(Edit<'a>, &'a Value),
    CompleteUpload(Edit<'a>, &'a str),
    Refresh(Edit<'a>),
    Save(Edit<'a>),
    Cancel(Edit<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub status: u16,
    pub code: &'static str,
    pub message: &'static str,
}
type Result<T> = std::result::Result<T, Failure>;

fn error(status: u16, code: &'static str, message: &'static str) -> Failure {
    Failure {
        status,
        code,
        message,
    }
}

impl From<Error> for Failure {
    fn from(value: Error) -> Self {
        match value {
            Error::AccessDenied => {
                error(403, "access_denied", "Content preparation access denied.")
            }
            Error::RevisionConflict => conflict(),
            Error::NotFound => missing(),
            Error::InvalidInput => error(400, "invalid_input", "Invalid preparation."),
            Error::ContentHeld => error(400, "content_held", "The content is unavailable."),
            Error::Unavailable => error(
                503,
                "unavailable",
                "Content preparation is temporarily unavailable.",
            ),
            Error::UnsupportedOperation => error(
                409,
                "unsupported_operation",
                "This operation is unsupported.",
            ),
        }
    }
}
fn conflict() -> Failure {
    error(
        409,
        "revision_conflict",
        "This preparation changed. Reload its current draft before saving.",
    )
}
fn missing() -> Failure {
    error(404, "not_found", "Preparation not found.")
}
fn invalid(message: &'static str) -> Failure {
    error(400, "invalid_input", message)
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Effect {
    /// Commit with current access, quota and the source-file audit record.
    InsertSource {
        value: Value,
    },
    InsertPresetVersion {
        id: String,
        value: Value,
    },
    PutPreset {
        value: Value,
    },
    PutDraft {
        value: Value,
    },
    InsertOperation {
        value: Value,
    },
    InsertReceipt {
        id: String,
        value: Value,
    },
}

#[derive(Debug, Serialize)]
pub struct Transaction {
    /// For a complete save this is the internal accepted operation, not the
    /// HTTP response. Call next() with the same IDs to finish before replying.
    pub result: Value,
    pub writes: Vec<Effect>,
}

fn access(view: &impl Editor, manage: bool) -> Result<()> {
    let scope = view.scope();
    if scope.tenant.trim().is_empty()
        || scope.cell.trim().is_empty()
        || identifier(scope.creator).is_err()
        || view.actor().is_empty()
    {
        return Err(Error::AccessDenied.into());
    }
    view.authorize(view.actor(), manage)?;
    Ok(())
}

fn manager(view: &impl Editor, create: bool) -> Result<()> {
    access(view, true).map_err(|e| {
        if e.code != "access_denied" {
            e
        } else {
            error(
                403,
                "access_denied",
                if create {
                    "Collection creation requires a Manager or administrator."
                } else {
                    "Collection management requires a Manager or administrator."
                },
            )
        }
    })
}

fn get_current(view: &impl Editor, id: &str) -> Result<Value> {
    identifier(id).map_err(|_| missing())?;
    let row = view
        .read(Record::Draft, id)?
        .filter(|d| d["id"] == id && scoped(view, d))
        .ok_or_else(missing)?;
    if row["schemaVersion"] != 1 {
        return Err(Error::InvalidInput.into());
    }
    Ok(row)
}

pub fn get(view: &impl Editor, id: &str) -> Result<Value> {
    access(view, false)?;
    get_current(view, id)
}

/// Project only the fields used in the draft picker. Callers supply a
/// consistent snapshot of the Creator's draft partition.
pub fn summaries(view: &impl Editor, drafts: &[Value]) -> Result<Vec<Value>> {
    access(view, false)?;
    let mut out = Vec::new();
    for d in drafts
        .iter()
        .filter(|d| scoped(view, d) && d["state"] != "cancelled")
    {
        let mut entry = json!({});
        identifier(text(&d["id"])?)?;
        text(&d["updatedAt"])?;
        for name in [
            "id",
            "title",
            "revision",
            "checkpoint",
            "state",
            "updatedAt",
            "entry",
            "units",
        ] {
            if let Some(value) = d.get(name) {
                entry[name] = value.clone();
            }
        }
        out.push(entry);
    }
    out.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
    Ok(out)
}

fn editable(view: &impl Editor, request: Edit<'_>) -> Result<Value> {
    let draft = get_current(view, request.id)?;
    if draft["state"] != "draft" || revision(&draft["revision"])? != request.expected_revision {
        return Err(conflict());
    }
    validation::draft(&draft)?;
    Ok(draft)
}

fn persist(
    view: &impl Editor,
    draft: &mut Value,
    op: &str,
    at: &str,
    writes: &mut Vec<Effect>,
) -> Result<()> {
    progress::checkpoint(draft, op, at)?;
    put(view, draft, writes)
}

fn put(view: &impl Editor, draft: &Value, writes: &mut Vec<Effect>) -> Result<()> {
    let items = list(&draft["objects"])?;
    if items.len() > 250 {
        return Err(invalid("Choose up to 250 intake objects."));
    }
    if validation::intake(items).is_err() {
        for o in items {
            if !o["existingCollection"].is_null()
                && !matches!(o["role"].as_str(), Some("original" | "excluded"))
            {
                return Err(invalid(
                    "A referenced Collection must remain a child grouping or be excluded.",
                ));
            }
            if o["role"] == "preview"
                && o["targets"].as_array().is_some_and(|targets| {
                    targets.iter().any(|id| {
                        items
                            .iter()
                            .any(|v| v["id"] == *id && v["role"] != "original")
                    })
                })
            {
                return Err(invalid(
                    "A preview must target original content, not another supporting file.",
                ));
            }
        }
        return Err(invalid("Invalid intake object."));
    }
    validation::draft(draft).map_err(|_| invalid("Invalid content preparation settings."))?;
    view.validate(draft)?;
    if serde_json::to_vec(draft)
        .map_err(|_| Error::InvalidInput)?
        .len()
        > 180000
    {
        return Err(invalid(
            "This preparation is too large. Split it into smaller batches.",
        ));
    }
    writes.push(Effect::PutDraft {
        value: draft.clone(),
    });
    Ok(())
}

fn bound_target(view: &impl Editor, r: &Value) -> Result<Value> {
    if r["kind"] == "collection" {
        manager(view, false)?;
    }
    target(view, r).map_err(|e| match e {
        Error::RevisionConflict => error(
            409,
            "revision_conflict",
            "The content changed. Refresh its preparation.",
        ),
        Error::NotFound => error(
            404,
            "not_found",
            "Choose available content owned by this Creator Identity.",
        ),
        Error::InvalidInput => invalid("Choose a valid content target."),
        other => other.into(),
    })
}

fn save(
    view: &impl Editor,
    mut draft: Value,
    op: &str,
    at: &str,
    writes: &mut Vec<Effect>,
) -> Result<Value> {
    validation::draft(&draft)?;
    for reference in list(&draft["units"])? {
        bound_target(view, reference)?;
    }
    choices::apply_defaults(view, &mut draft)?;
    let incomplete = !blockers(&draft)?.is_empty();
    view.validate(&draft)?;
    if draft["arrangement"] == "collection" {
        manager(view, true)?;
    }
    if incomplete {
        persist(view, &mut draft, op, at, writes)?;
        return Ok(json!({"state":"saved_incomplete","draft":draft}));
    }
    if draft["entry"]["target"].is_null() {
        let originals = list(&draft["objects"])?
            .iter()
            .filter(|o| o["role"] == "original")
            .collect::<Vec<_>>();
        if originals.is_empty() {
            return Err(error(
                400,
                "missing_original",
                "Select full content, or explicitly use promotional content as a standalone Work.",
            ));
        }
        if draft["arrangement"] == "work"
            && originals.len() > 1
            && originals.iter().any(|o| !o["existingWork"].is_null())
        {
            return Err(error(
                409,
                "unsupported_operation",
                "Existing Works retain their identities. Choose a Collection or Separate Works for these items.",
            ));
        }
    }
    if !matches!(
        draft["arrangement"].as_str(),
        Some("work" | "collection" | "separate_works")
    ) || view.read(Record::Operation, op)?.is_some()
    {
        return Err(conflict());
    }
    let operation = json!({"id":op,"draft":draft,"state":"accepted","createdAt":at});
    writes.push(Effect::InsertOperation {
        value: operation.clone(),
    });
    draft["state"] = json!("accepted");
    persist(view, &mut draft, op, at, writes)?;
    Ok(operation)
}

impl Action<'_> {
    fn input(self, actor: &str) -> Value {
        let (action, edit, extra) = match self {
            Self::Begin { entry, .. } => {
                return json!({"action":"begin","actorId":actor,"entry":entry});
            }
            Self::Revise(edit, p) => ("revise", edit, Some(("patch", p.clone()))),
            Self::Object(edit, p) => ("object", edit, Some(("input", p.clone()))),
            Self::StageUpload(edit, p) => ("stage-upload", edit, Some(("input", p.clone()))),
            Self::CompleteUpload(edit, id) => {
                ("complete-upload", edit, Some(("objectId", json!(id))))
            }
            Self::Refresh(edit) => ("refresh-references", edit, None),
            Self::Save(edit) => ("save-draft", edit, None),
            Self::Cancel(edit) => ("cancel", edit, None),
        };
        let mut v = json!({"action":action,"id":edit.id,"expectedRevision":edit.expected_revision});
        if let Some((key, field)) = extra {
            v[key] = field;
        }
        v
    }
    fn replay(self, view: &impl Editor, op: &str, value: &Value) -> Result<()> {
        let (id, draft) = match self {
            Self::Save(edit) => {
                let d = &value["draft"];
                match value["state"].as_str() {
                    Some("accepted")
                        if value["id"] == op && d["revision"] == edit.expected_revision =>
                    {
                        let mut persisted =
                            view.read(Record::Operation, op)?.ok_or_else(conflict)?;
                        if persisted["state"] == "completed" {
                            persisted["state"] = json!("accepted");
                            persisted
                                .as_object_mut()
                                .ok_or_else(conflict)?
                                .remove("completedAt");
                        }
                        if persisted != *value {
                            return Err(conflict());
                        }
                    }
                    Some("saved_incomplete")
                        if edit.expected_revision.checked_add(1) == d["revision"].as_u64()
                            && d["state"] == "draft" => {}
                    _ => return Err(conflict()),
                }
                (edit.id, d)
            }
            Self::Begin { entry, .. } => {
                if value["actorId"] != view.actor()
                    || value["entry"] != *entry
                    || value["revision"] != 1
                    || value["state"] != "draft"
                {
                    return Err(conflict());
                }
                if entry["intent"] == "collection" {
                    manager(view, true)?;
                }
                if entry["target"]["kind"] == "collection" {
                    manager(view, false)?;
                }
                (identifier(text(&value["id"])?)?, value)
            }
            Self::Revise(edit, _)
            | Self::Object(edit, _)
            | Self::Refresh(edit)
            | Self::StageUpload(edit, _)
            | Self::CompleteUpload(edit, _) => {
                let d = if matches!(self, Self::StageUpload(..)) {
                    let expected = &fingerprint(&json!([edit.id, op, "source"]))[..40];
                    if value["file"]["fileId"] != expected
                        || value["file"]["creatorId"] != view.scope().creator
                        || value["file"]
                            .get("tenantId")
                            .is_some_and(|t| t != view.scope().tenant)
                        || value["objectId"] != fingerprint(&json!([edit.id, op]))[..40]
                    {
                        return Err(conflict());
                    }
                    &value["draft"]
                } else {
                    value
                };
                if d["state"] != "draft"
                    || edit.expected_revision.checked_add(1) != d["revision"].as_u64()
                {
                    return Err(conflict());
                }
                if matches!(self,Self::Revise(_,p) if p["arrangement"]=="collection") {
                    manager(view, true)?;
                }
                if matches!(self,Self::Object(_,p) if p["collection"]["kind"]=="collection")
                    || matches!(self, Self::Refresh(_)) && d["arrangement"] == "collection"
                {
                    manager(view, false)?;
                }
                (edit.id, d)
            }
            Self::Cancel(edit) => {
                if value["state"] != "cancelled"
                    || edit.expected_revision.checked_add(1) != value["revision"].as_u64()
                {
                    return Err(conflict());
                }
                (edit.id, value)
            }
        };
        if !scoped(view, draft) || draft["id"] != id || draft["schemaVersion"] != 1 {
            return Err(conflict());
        }
        if value["state"] != "accepted"
            && draft["operationIds"]
                .as_array()
                .and_then(|ids| ids.last())
                .is_none_or(|last| last != op)
        {
            return Err(conflict());
        }
        if matches!(self, Self::Save(_)) && draft["arrangement"] == "collection" {
            manager(view, true)?;
        }
        Ok(())
    }
}

pub fn command(
    view: &impl Editor,
    operation: &str,
    at: &str,
    action: Action<'_>,
) -> Result<Transaction> {
    access(view, false)?;
    identifier(operation).map_err(|_| invalid("Use a stable operation identity."))?;
    time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
        .map_err(|_| Error::InvalidInput)?;
    if let Action::Begin { entry, .. } = action {
        begin::check_entry(entry)?;
    }
    // The gateway bounds raw request size. Check structural limits before
    // cloning, canonical hashing or trimming an authored body.
    if let Action::Object(_, input) = action
        && let Some(body) = input.get("body")
    {
        validation::body(body)?;
    }
    let digest = fingerprint(&action.input(view.actor()));
    if let Some(mut receipt) = view.read(Record::Receipt, operation)? {
        if receipt["digest"] != digest {
            return Err(error(
                409,
                "revision_conflict",
                "This operation identity was used with different content.",
            ));
        }
        let result = receipt["result"].take();
        action.replay(view, operation, &result)?;
        return Ok(Transaction {
            result,
            writes: vec![],
        });
    }
    let mut writes = Vec::new();
    let result = match action {
        Action::Save(edit) => save(view, editable(view, edit)?, operation, at, &mut writes)?,
        Action::Begin { entry, new_id } => {
            let draft = begin::open(view, new_id, entry, operation, at)?;
            put(view, &draft, &mut writes)?;
            draft
        }
        Action::StageUpload(edit, input) => {
            let mut draft = editable(view, edit)?;
            let (file, id) = objects::stage(view, &mut draft, operation, input, at)?;
            writes.push(Effect::InsertSource {
                value: file.clone(),
            });
            persist(view, &mut draft, operation, at, &mut writes)?;
            json!({"file":file,"objectId":id,"draft":draft})
        }
        Action::Cancel(edit)
        | Action::Revise(edit, _)
        | Action::Object(edit, _)
        | Action::CompleteUpload(edit, _)
        | Action::Refresh(edit) => {
            let mut draft = editable(view, edit)?;
            match action {
                Action::Cancel(_) => draft["state"] = json!("cancelled"),
                Action::Revise(_, patch) => revise::revise(view, &mut draft, patch)?,
                Action::Object(_, input) => objects::add(view, &mut draft, operation, input)?,
                Action::CompleteUpload(_, object_id) => {
                    objects::complete(view, &mut draft, object_id)?
                }
                Action::Refresh(_) => revise::refresh(view, &mut draft)?,
                _ => return Err(Error::InvalidInput.into()),
            }
            persist(view, &mut draft, operation, at, &mut writes)?;
            draft
        }
    };
    writes.push(Effect::InsertReceipt {
        id: operation.to_owned(),
        value: json!({"digest":digest,"result":result,"createdAt":at}),
    });
    Ok(Transaction { result, writes })
}

/// Preview a private save only. Publication review needs separate host-bound
/// policies and release evidence. Invalidate this snapshot on any edit.
pub fn review_save(
    view: &impl Editor,
    edit: Edit<'_>,
    review_id: &str,
    at: &str,
) -> Result<Transaction> {
    access(view, false)?;
    identifier(review_id)?;
    review_snapshot(view, editable(view, edit)?, review_id, "save", at)
}

fn review_snapshot(
    view: &impl Editor,
    mut draft: Value,
    review_id: &str,
    action: &str,
    at: &str,
) -> Result<Transaction> {
    if let Some(r) = draft["entry"].get("target") {
        bound_target(view, r)?;
    }
    for r in list(&draft["units"])? {
        bound_target(view, r)?;
    }
    let expiry = time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
        .map_err(|_| Error::InvalidInput)?
        .to_offset(time::UtcOffset::UTC)
        .checked_add(time::Duration::minutes(5))
        .ok_or(Error::InvalidInput)?;
    let expires = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        expiry.year(),
        u8::from(expiry.month()),
        expiry.day(),
        expiry.hour(),
        expiry.minute(),
        expiry.second(),
        expiry.millisecond()
    );
    draft
        .as_object_mut()
        .ok_or(Error::InvalidInput)?
        .remove("review");
    let targets = if let Some(r) = draft["entry"].get("target") {
        json!([r])
    } else {
        draft["units"].clone()
    };
    let review = json!({"id":review_id,"workflowRevision":draft["revision"],"fingerprint":fingerprint(&draft),
        "expiresAt":expires,"action":action,"targets":targets,"blockers":blockers(&draft)?});
    draft["review"] = review.clone();
    let mut writes = vec![];
    put(view, &draft, &mut writes)?;
    Ok(Transaction {
        result: json!({"draft":draft,"review":review}),
        writes,
    })
}
