//! Advance one accepted native Work command. Read each step from a new
//! conditional snapshot. The workflow itself is the durable cursor.
use super::super::{eligibility, works};
use super::{
    Authority, Context, Error, Result, Studio, Value, bound_target, collection, current,
    fingerprint, get_current, hierarchy, identifier, json, list, revision, stale, text,
    unavailable, wrong_home,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Resolve the actual current actor and product policy. All reads and
/// decisions must be guarded through the output transaction.
pub trait Execution: Authority {
    /// Verify the exact output, any matching private companion, eligibility
    /// and current source permissions. This method may only read evidence.
    /// Return false for a confirmed denial and an error for unavailable proof.
    fn output_allowed(&self, work: &Value, output: &Value, full: Option<&Value>) -> Result<bool>;
}

/// The new private release and the publication belong in one transaction.
/// Project the publication using only the saved settings, reviewed manifest,
/// previous native record and host defaults. Persist its intent, placements
/// and discovery change in the same transaction.
#[derive(Debug)]
#[must_use]
pub struct Publish {
    pub work: Value,
    pub output: Value,
    pub full: Option<Value>,
    pub previous: Option<Value>,
    pub release: Value,
}

#[derive(Debug)]
#[must_use]
pub enum Step {
    /// A future or terminal command requires no writes.
    Idle,
    /// Stop at the first confirmed change. Preserve all prior effects.
    NeedsReview {
        release: Value,
    },
    Publish(Box<Publish>),
    /// Commit both records only after checking all publication receipts.
    Finish {
        release: Value,
        draft: Value,
    },
}

const CHANGED: &str = "The reviewed native Publication changed.";
const HOLD: &str = "Publication access changed. Review this release.";

pub(super) fn review(mut release: Value, message: &str) -> Step {
    release["state"] = json!("needs_review");
    release["error"] = json!(message);
    Step::NeedsReview { release }
}

fn timestamp(v: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(v, &Rfc3339).map_err(|_| unavailable())
}

// Reconstruct the reviewed intent from the admission and any committed
// gallery revisions, then require the original operation receipt.
// Expiry fences initial acceptance only. It cannot invalidate a schedule
// simply because the publisher was supposed to start days later.
fn receipt(
    view: &impl Studio,
    host: &impl Execution,
    draft: &Value,
    release: &Value,
) -> Result<()> {
    let mut frozen = draft.clone();
    collection::restore_revisions(&mut frozen, release)?;
    let review = frozen
        .as_object_mut()
        .and_then(|v| v.remove("review"))
        .ok_or_else(stale)?;
    let operation = frozen["operationIds"]
        .as_array_mut()
        .and_then(Vec::pop)
        .ok_or_else(stale)?;
    let op = identifier(text(&operation)?)?;
    frozen["state"] = json!("draft");
    let digest = fingerprint(&json!([
        draft["id"],
        draft["revision"],
        release["id"],
        review["fingerprint"]
    ]));
    let stored = host.release_receipt(op)?.ok_or_else(stale)?;
    if wrong_home(view, &stored)
        || draft["state"] != "accepted"
        || draft["revision"] != release["revision"]
        || revision(&draft["revision"]).is_err()
        || review["workflowRevision"] != draft["revision"]
        || review["id"] != release["id"]
        || release["reviewId"] != release["id"]
        || stored["reviewId"] != release["id"]
        || stored["digest"] != digest
        || !matches!(review["action"].as_str(), Some("publish" | "schedule"))
        || !list(&review["blockers"])?.is_empty()
        || review["fingerprint"] != release["fingerprint"]
        || fingerprint(&frozen) != release["fingerprint"]
    {
        return Err(stale());
    }
    Ok(())
}

/// True only for the shape handled by this driver. This is a routing hint.
/// Always call [plan] under full authority before changing any state.
pub fn supports(draft: &Value, release: &Value) -> bool {
    let settings = &draft["settings"];
    settings["access"] == "free"
        && release.get("offerFingerprint").is_none()
        && release.get("collectionsCompleted").is_none()
        && draft["units"]
            .as_array()
            .is_some_and(|units| !units.is_empty() && units.iter().all(|u| u["kind"] == "work"))
        && native_only(draft, release)
}

pub(super) fn native_only(draft: &Value, release: &Value) -> bool {
    draft["settings"]["announce"]["mode"] == "off"
        && draft["releaseScope"].is_null()
        && release["announcementTrigger"]["behaviour"] == "off"
        && [
            "purpose",
            "announcementReleaseId",
            "announcementActivation",
            "operationId",
            "announcementDraftContent",
        ]
        .iter()
        .all(|k| release.get(*k).is_none())
        && ["connected", "announcementMediaFiles"]
            .iter()
            .all(|k| release[*k].as_array().is_some_and(Vec::is_empty))
        && release["announcementMediaSources"]
            .as_object()
            .is_some_and(|v| v.is_empty())
}

/// Execute as the saved actor in the original tenant, Creator and home cell.
/// After contention or a lost response, discard the step and re-plan. An error
/// never authorizes a partial write or a second attempt at a remote effect.
pub fn plan(
    view: &impl Studio,
    id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &impl Execution,
) -> Result<Step> {
    match advance(view, id, at, ctx, host, None)? {
        collection::Step::Work(step) => Ok(step),
        collection::Step::Publish(_) => Err(unavailable()),
    }
}

pub(super) fn advance(
    view: &impl Studio,
    id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &impl Execution,
    galleries: Option<&dyn collection::Execution>,
) -> Result<collection::Step> {
    let yield_work = |step| Ok(collection::Step::Work(step));
    let mut release = super::super::super::read(view, id)?.ok_or(Error::NotFound)?;
    let scope = view.scope();
    if wrong_home(view, &release)
        || release["actorId"] != view.actor()
        || wrong_home(view, ctx.creator)
        || (ctx.creator["creatorId"] != scope.creator && ctx.creator["id"] != scope.creator)
        || ctx.creator.get("id").is_some_and(|v| v != scope.creator)
    {
        return Err(Error::AccessDenied.into());
    }
    match release["state"].as_str() {
        Some("completed" | "cancelled" | "needs_review") => return yield_work(Step::Idle),
        Some("accepted") => (),
        _ => return Err(stale()),
    }
    let draft = get_current(view, text(&release["draftId"])?)?;
    if wrong_home(view, &draft) {
        return Err(Error::AccessDenied.into());
    }
    let supported = if galleries.is_some() {
        view.authorize(view.actor(), true)?;
        collection::supports(&draft, &release)
    } else {
        supports(&draft, &release)
    };
    if !supported
        || ctx.activation != (release["announcementActivationProtocol"] == 1)
        || release
            .get("announcementActivationProtocol")
            .is_some_and(|v| v != 1)
        || release.get("scheduledAt") != draft["settings"]["releaseTime"].get("instant")
    {
        return Err(unavailable());
    }
    receipt(view, host, &draft, &release)?;
    let outputs = list(&release["outputs"])?;
    let full = list(&release["fullOutputs"])?;
    let done = list(&release["completed"])?;
    if release.get("collectionsCompleted").is_some() && done.len() != outputs.len()
        || done.len() > outputs.len()
        || done
            .iter()
            .zip(outputs)
            .any(|(key, item)| key != &item["id"])
    {
        return Err(stale());
    }
    let now = timestamp(at)?;
    if let Some(due) = release.get("scheduledAt") {
        let due = timestamp(text(due)?)?;
        if now < due {
            return yield_work(Step::Idle);
        }
        if (now - due).whole_milliseconds() > 86_400_000 {
            return yield_work(review(
                release,
                "The release exceeded its allowed lateness. Review a new release time.",
            ));
        }
    }
    if ctx.rules_revision.is_null() {
        return Err(unavailable());
    }
    if release["creatorFingerprint"] != fingerprint(ctx.creator)
        || release["blockRulesRevision"] != *ctx.rules_revision
    {
        return yield_work(review(
            release,
            "Creator settings or announcement block rules changed. Review this release again.",
        ));
    }
    let checked = galleries
        .map(|driver| collection::verify(view, host, driver, &draft, &release))
        .transpose()?;
    // A gallery commit advances its own revision. On restart the scoped
    // checkpoint above authenticates the new complete membership and graph.
    if release.get("collectionsCompleted").is_none()
        && release["hierarchyFingerprint"] != hierarchy::digest(view, host, &draft)?
    {
        return yield_work(review(
            release,
            "Included grouping contents changed after review.",
        ));
    }
    for destination in list(&draft["settings"]["publishDestinations"])? {
        if !host.is_native(text(&destination["destination"])?) {
            return Err(unavailable());
        }
    }
    current::bindings(view, &draft, &release, &ctx)?;
    host.validate_trigger(&release["announcementTrigger"])?;
    eligibility::ready(&draft)?;
    let selected = eligibility::select(
        host,
        &draft,
        text(&draft["review"]["action"])?,
        text(&release["createdAt"])?,
        true,
    )?;
    current::outputs(view, &draft, &release, selected)?;
    // A successful earlier transaction is never replayed. A later external
    // edit to that publication requires review, even when its ID is unchanged.
    let visibility = match &draft["settings"]["visibility"] {
        Value::Null => "public",
        choice => text(choice)?,
    };
    for (index, output) in outputs.iter().take(done.len()).enumerate() {
        if galleries.is_some() {
            // A later gallery commit is a new publication decision, even if
            // a prior Work transaction returned a matching live result.
            let work = match bound_target(view, &output["subject"]) {
                Ok(work) => work,
                Err(e) if matches!(e.code, "revision_conflict" | "not_found") => {
                    return yield_work(review(release, e.message));
                }
                Err(e) => return Err(e),
            };
            if wrong_home(view, &work) {
                return Err(Error::AccessDenied.into());
            }
            if !host.publish_allowed(&work)?
                || !host.output_allowed(&work, output, full.get(index))?
            {
                return yield_work(review(release, HOLD));
            }
        }
        let rows = works::native(view, host, text(&output["subject"]["id"])?)?;
        if rows.len() != 1
            || rows[0]["status"] != "live"
            || rows[0]["providerData"]["contentRepresentation"]["manifest"] != *output
            || rows[0]["visibility"] != visibility
        {
            return yield_work(review(release, CHANGED));
        }
    }
    if let Some(output) = outputs.get(done.len()) {
        let subject = &output["subject"];
        let key = text(&subject["id"])?;
        let work = match bound_target(view, subject) {
            Ok(work) => work,
            Err(e) if matches!(e.code, "revision_conflict" | "not_found") => {
                return yield_work(review(release, e.message));
            }
            Err(e) => return Err(e),
        };
        if wrong_home(view, &work) {
            return Err(Error::AccessDenied.into());
        }
        let companion = full.get(done.len());
        if !host.publish_allowed(&work)? || !host.output_allowed(&work, output, companion)? {
            return yield_work(review(release, HOLD));
        }
        let rows = works::native(view, host, key)?;
        if release["publicationFingerprints"][key] != fingerprint(&json!(rows)) {
            return yield_work(review(release, CHANGED));
        }
        if rows.len() > 1 {
            return yield_work(review(
                release,
                "Choose the native Publication copy from Work management.",
            ));
        }
        let output = output.clone();
        let full = companion.cloned();
        release["completed"]
            .as_array_mut()
            .ok_or_else(stale)?
            .push(output["id"].clone());
        return yield_work(Step::Publish(Box::new(Publish {
            work,
            output,
            full,
            previous: rows.into_iter().next(),
            release,
        })));
    }
    if let Some(checked) = checked {
        return collection::publish(view, host, checked, draft, release, at);
    }
    yield_work(finish(release, draft, at)?)
}

pub(super) fn finish(mut release: Value, mut draft: Value, at: &str) -> Result<Step> {
    release["state"] = json!("completed");
    release["completedAt"] = json!(at);
    draft["state"] = json!("completed");
    draft["updatedAt"] = json!(at);
    draft.as_object_mut().ok_or_else(stale)?.remove("review");
    Ok(Step::Finish { release, draft })
}
