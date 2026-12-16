//! Admission of one reviewed intent. Hosts must guard the complete read set,
//! write all three rows atomically, and drive the saved release separately.
//! An admitted intent is never proof of execution or delivery.
pub mod collection;
mod current;
pub mod work;
use super::{
    Context, Error, Evidence, Failure, Plan, Request, Result, Route, Studio, Value, bound_target,
    error, fingerprint, get_current, hierarchy, http, identifier, invalid, issue, json, list,
    revision, text, unavailable, wrong_home,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// All inputs come from the same authorized snapshot as the draft. A host
/// takes any physical media evidence before the commit, then conditions the
/// transaction on its exact matching receipts, custody and immutable versions.
pub trait Authority: Evidence {
    /// Read the scoped release receipt, including a guard for absence.
    /// This is a different namespace from save and editor receipts.
    fn release_receipt(&self, operation: &str) -> Result<Option<Value>>;
    /// Require fresh custody and integrity checks for precisely these files.
    /// No new upload, delivery or entitlement is permitted at this boundary.
    fn guard_media(&self, review: &str, files: &[Value]) -> Result<()>;
}

/// Store these three records in one conditional transaction. Keep any
/// host-specific audit and ownership evidence in that same transaction.
#[derive(Debug)]
#[must_use]
pub struct Commit {
    pub operation: String,
    pub receipt: Value,
    pub release: Value,
    pub draft: Value,
}

/// Neither case is an HTTP response. Re-authorize the saved actor, execute
/// or reconcile via the existing durable worker and read fresh status.
#[derive(Debug)]
#[must_use]
pub enum Admission {
    Commit(Box<Commit>),
    /// Already admitted or completed. Never create a second command.
    Replay {
        release_id: String,
    },
}

fn stale() -> Failure {
    issue(
        "review_stale",
        "Review the current exact release before publishing.",
    )
}

fn mismatch() -> Failure {
    issue(
        "revision_conflict",
        "This release request identity was used for a different review.",
    )
}

fn fresh(draft: &Value, release: &Value, body: &Value, at: &str) -> Result<()> {
    let review = &draft["review"];
    let now = OffsetDateTime::parse(at, &Rfc3339).map_err(|_| unavailable())?;
    let expires = review["expiresAt"]
        .as_str()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .ok_or_else(stale)?;
    let mut unsigned = draft.clone();
    unsigned.as_object_mut().ok_or_else(stale)?.remove("review");
    if expires <= now
        || draft["state"] != "draft"
        || release["state"] != "prepared"
        || draft["revision"] != body["expectedRevision"]
        || revision(&draft["revision"]).is_err()
        || review["workflowRevision"] != draft["revision"]
        || review["id"] != release["reviewId"]
        || release["revision"] != draft["revision"]
        || review["fingerprint"] != body["fingerprint"]
        || !review["blockers"].as_array().is_some_and(Vec::is_empty)
        || release["fingerprint"] != fingerprint(&unsigned)
        || release["fingerprint"] != body["fingerprint"]
    {
        return Err(stale());
    }
    Ok(())
}

/// Plan a guarded admission for a native release or unsent announcement.
/// Discard the entire plan after contention. If the commit response is lost,
/// retry the request with its original operation ID against a fresh snapshot.
pub fn plan(
    view: &impl Studio,
    request: &Request,
    at: &str,
    ctx: Context<'_>,
    host: &impl Authority,
) -> Result<Admission> {
    if request.route() != Route::AcceptRelease
        || !matches!(http::plan(view, request, "", at)?, Plan::AcceptRelease)
    {
        return Err(Error::InvalidInput.into());
    }
    let body = request.body();
    let operation = identifier(body["operationId"].as_str().unwrap_or_default())
        .map_err(|_| invalid("Use a stable release operation identity."))?;
    let id = request.id();
    let digest = fingerprint(&json!([
        id,
        body["expectedRevision"],
        body["reviewId"],
        body["fingerprint"]
    ]));
    let previous = host.release_receipt(operation)?;
    if previous.as_ref().is_some_and(|v| {
        wrong_home(view, v) || v["digest"] != digest || v["reviewId"] != body["reviewId"]
    }) {
        return Err(mismatch());
    }
    let mut draft = get_current(view, id)?;
    if wrong_home(view, &draft) {
        return Err(Error::AccessDenied.into());
    }
    let key = body["reviewId"].as_str().ok_or_else(stale)?;
    let mut release = super::super::read(view, key)?.ok_or_else(stale)?;
    if wrong_home(view, &release) || release["reviewId"] != key {
        return Err(stale());
    }
    if matches!(release["state"].as_str(), Some("accepted" | "completed")) {
        if release["draftId"] != id
            || release["fingerprint"] != body["fingerprint"]
            || release["fingerprint"].as_str().is_none_or(str::is_empty)
        {
            return Err(issue(
                "review_stale",
                "This release identity belongs to another review.",
            ));
        }
        return Ok(Admission::Replay {
            release_id: key.to_owned(),
        });
    }
    if previous.is_some() || release["draftId"] != id {
        return Err(stale());
    }
    if let Some(hash) = release.get("hierarchyFingerprint")
        && hash != &hierarchy::digest(view, host, &draft)?
    {
        return Err(issue(
            "review_stale",
            "Included grouping contents changed after review.",
        ));
    }
    fresh(&draft, &release, body, at)?;
    current::verify(view, host, &ctx, &draft, &release, at)?;
    let ids = draft["operationIds"]
        .as_array_mut()
        .ok_or_else(unavailable)?;
    ids.push(json!(operation));
    draft["state"] = json!("accepted");
    release["state"] = json!("accepted");
    Ok(Admission::Commit(Box::new(Commit {
        operation: operation.to_owned(),
        receipt: json!({"digest":digest,"reviewId":key}),
        release,
        draft,
    })))
}
