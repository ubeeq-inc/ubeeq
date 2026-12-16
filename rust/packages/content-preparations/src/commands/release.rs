//! Lifecycle commands for an already prepared release. The client never
//! supplies a publishing actor, a cleanup target or a replacement command.
use super::{
    Edit, Error, Failure, Result, Value, access, bound_target, conflict, error, get_current,
    http::Studio, identifier, json, list, revision, text,
};
use serde::Serialize;

pub mod review;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Each transition needs a conditional write with the caller's active
/// authority and the complete source read set. Only a subsequent read
/// may authorize a callback or a client response.
#[derive(Debug, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
#[must_use]
pub enum Control {
    /// Write the release, reopened draft and host audit in one commit.
    /// Then re-enter the command, including after an ambiguous failure.
    Cancel { release: Value, draft: Value },
    /// Cancel the exact original connected commands as the original actor.
    /// Do not acknowledge a failure or an unknown outcome.
    Cleanup { release: Value },
    /// Conditionally record acceptance. The configured release runner
    /// must execute the original command, then read status under fresh
    /// authority. This step alone does not imply delivery.
    Resume { release: Value },
}

fn missing() -> Failure {
    error(404, "not_found", "Release not found.")
}
fn reconciliation() -> Failure {
    error(
        409,
        "announcement_reconciliation_required",
        "This release needs its original activation-phase provenance.",
    )
}

pub(super) fn read(view: &impl Studio, id: &str) -> Result<Option<Value>> {
    access(view, false)?;
    if identifier(id).is_err() {
        return Ok(None);
    }
    let scope = view.scope();
    Ok(view.release(id)?.filter(|v| {
        v["id"] == id
            && v["creatorId"] == scope.creator
            && v.get("tenantId").is_none_or(|t| t == scope.tenant)
            && v.get("cellId").is_none_or(|c| c == scope.cell)
    }))
}
fn draft(view: &impl Studio, current: &Value) -> Result<Value> {
    let d = get_current(view, text(&current["draftId"])?)?;
    if d.get("cellId").is_some_and(|c| c != view.scope().cell) {
        return Err(missing());
    }
    Ok(d)
}

fn summary(current: &Value, draft: Value) -> Result<Value> {
    let mut out = json!({"id":current["id"],"state":current["state"],"draft":draft,
        "completed":list(&current["completed"])?.len(),"total":list(&current["outputs"])?.len()});
    for key in ["scheduledAt", "error", "announcementReleaseId"] {
        if let Some(v) = current.get(key) {
            out[key] = v.clone();
        }
    }
    let activation = &current["announcementActivation"];
    if !activation.is_null() {
        let phase = text(&activation["phase"])?;
        let mut info = json!({"phase":phase});
        if let Some(items) = activation.get("resources") {
            let mut resources = vec![];
            for resource in list(items)? {
                let mut entry = json!({});
                for field in [
                    "kind",
                    "id",
                    "revision",
                    "contentFingerprint",
                    "destination",
                ] {
                    entry[field] = json!(text(&resource[field])?);
                }
                resources.push(entry);
            }
            info["resources"] = json!(resources);
        }
        out["announcementActivation"] = info;
    }
    Ok(out)
}

/// Do not expose the full release or its internal media or command data.
pub fn status(view: &impl Studio, id: &str) -> Result<Value> {
    let current = read(view, id)?.ok_or_else(missing)?;
    summary(&current, draft(view, &current)?)
}

pub(super) fn cancel(view: &impl Studio, edit: Edit<'_>, at: &str) -> Result<super::http::Plan> {
    use super::http::{Plan, read as reply};
    let mut release = read(view, edit.id)?.ok_or_else(missing)?;
    let mut d = draft(view, &release)?;
    for item in list(&d["units"])?
        .iter()
        .filter(|v| v["kind"] == "collection")
    {
        bound_target(view, item)?;
    }
    if release["state"] == "cancelled" {
        return Ok(if release["cancellationPending"] == true {
            text(&release["actorId"])?;
            Plan::Control(Control::Cleanup { release })
        } else {
            reply(d)
        });
    }
    if !matches!(release["state"].as_str(), Some("accepted" | "needs_review"))
        || revision(&d["revision"])? != edit.expected_revision
    {
        return Err(error(
            409,
            "revision_conflict",
            "The release progressed. Reload its status before cancelling remaining work.",
        ));
    }
    OffsetDateTime::parse(at, &Rfc3339).map_err(|_| Error::InvalidInput)?;
    text(&release["actorId"])?;
    release["state"] = json!("cancelled");
    release["cancellationPending"] = json!(true);
    d["state"] = json!("draft");
    d["revision"] = json!(super::super::next_revision(&d["revision"])?);
    d["updatedAt"] = json!(at);
    d.as_object_mut().ok_or_else(conflict)?.remove("review");
    Ok(Plan::Control(Control::Cancel { release, draft: d }))
}

/// Acknowledge a completed cleanup against the exact original release.
/// Only the release is updated. A later edit of the draft must survive.
/// The host checks the callback outcome before using this command.
pub fn acknowledge_cleanup(view: &impl Studio, pending: &Value) -> Result<Value> {
    let mut observed = read(view, text(&pending["id"])?)?.ok_or_else(missing)?;
    if &observed != pending
        || observed["state"] != "cancelled"
        || observed["cancellationPending"] != true
    {
        return Err(conflict());
    }
    observed["cancellationPending"] = json!(false);
    Ok(observed)
}

fn resumable(current: &Value) -> bool {
    let phase = &current["announcementActivation"];
    current["announcementActivationProtocol"] == 1
        && matches!(current["state"].as_str(), Some("accepted" | "needs_review"))
        && current["fingerprint"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && if phase.is_null() {
            current["announcementReleaseId"].is_null()
        } else {
            phase["releaseFingerprint"] == current["fingerprint"]
        }
}

/// Hosts that cannot run the original command must decline this plan
/// before committing any mutation.
pub fn resume(view: &impl Studio, id: &str) -> Result<Control> {
    let mut release = read(view, id)?
        .filter(resumable)
        .ok_or_else(reconciliation)?;
    let original = draft(view, &release)?;
    let require_manager = list(&original["units"])?
        .iter()
        .any(|v| v["kind"] == "collection");
    if !view.release_actor_allowed(text(&release["actorId"])?, require_manager)? {
        return Err(error(
            403,
            "access_denied",
            "Current release actor access is required.",
        ));
    }
    if original["state"] != "accepted" {
        return Err(error(
            409,
            "review_stale",
            "The original accepted preparation changed.",
        ));
    }
    release["state"] = json!("accepted");
    release
        .as_object_mut()
        .ok_or_else(conflict)?
        .remove("error");
    Ok(Control::Resume { release })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_contains_safe_resource_references_only() {
        let resource = json!({"kind":"collection","id":"c","revision":"2","contentFingerprint":"stamp","destination":"profile"});
        let mut private = resource.clone();
        private["source"] = json!("private-object");
        let row = json!({"id":"release","state":"needs_review","completed":[{}],"outputs":[{},{}],
        "connected":[{"account":"private"}],"actorId":"before","announcementActivation":{
          "phase":"admission_accepted","resources":[private],"activeMediaKeys":["internal"]
        }});
        assert_eq!(
            summary(&row, json!({"id":"draft"})).unwrap(),
            json!({
                "id":"release","state":"needs_review","completed":1,"total":2,"draft":{"id":"draft"},
                "announcementActivation":{"phase":"admission_accepted","resources":[resource]}
            })
        );
    }

    #[test]
    fn resumption_requires_the_original_activation() {
        let mut row = json!({"announcementActivationProtocol":1,"fingerprint":"stamp","state":"needs_review"});
        assert!(resumable(&row));
        row["announcementReleaseId"] = json!("detached");
        assert!(!resumable(&row));
        row["announcementActivation"] = json!({"releaseFingerprint":"previous"});
        assert!(!resumable(&row));
        row["announcementActivation"]["releaseFingerprint"] = json!("stamp");
        assert!(resumable(&row));
        row["state"] = json!("completed");
        assert!(!resumable(&row));
        row["state"] = json!("accepted");
        row.as_object_mut().unwrap().remove("fingerprint");
        assert!(!resumable(&row));
    }
}
