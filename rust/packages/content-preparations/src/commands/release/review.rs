//! Prepare a native release for review. The returned release and draft are
//! private records. Only the projected response may leave the host, after
//! committing both records against the exact authoring and policy snapshot.
//! Review never accepts a release or starts a publisher.
use crate::commands::{
    Error, Failure, Result, Value,
    announcement::{self, trigger, wrong_home},
    bound_target, conflict, error, fingerprint, get_current,
    http::{self, Plan, Request, Route, Studio},
    identifier, invalid, json, list,
    representations::{self, Media},
    review_snapshot, revision, scoped, text, validation,
};

pub mod accept;
mod eligibility;
mod hierarchy;
mod offer;
pub mod targets;
mod works;
use eligibility::issue;

fn unavailable() -> Failure {
    Error::Unavailable.into()
}

/// Values resolved by the host inside the guarded read set.
pub struct Context<'a> {
    pub creator: &'a Value,
    pub rules_revision: &'a Value,
    pub activation: bool,
    pub destinations: &'a [Value],
}

/// Host-owned, tenant-, Creator- and cell-scoped policy and publication
/// evidence. Bind every read (including absence) and every media decision to
/// the conditional write. Retrying a materialization must refresh authority.
pub trait Evidence: Media {
    fn is_native(&self, destination: &str) -> bool;
    fn connected_runtime(&self) -> bool;
    /// Resolve the IANA time zone, local clock time and selected occurrence
    /// against the saved offset and UTC instant. Reject gaps and mismatches.
    fn validate_release_time(&self, civil_time: &Value) -> Result<()>;
    /// Complete list in storage order, including hidden or retired rows.
    fn publications(&self, work_id: &str) -> Result<Vec<Value>>;
    /// The current publication hold and rights decision for this Work.
    fn publish_allowed(&self, work: &Value) -> Result<bool>;
    /// Direct membership records in canonical position order.
    fn members(&self, collection_id: &str) -> Result<Vec<Value>>;
    /// Prove current custody and preview policy for an embedded manifest.
    fn verify_live_preview(&self, work: &Value, publication: &Value) -> Result<()>;
    /// A host-authorized current premium collection offer. Resolve under
    /// the same actor and deployment as this draft. Bind the exact offer
    /// version, payment connection and eligibility to the final commit.
    /// Older hosts keep premium review disabled until they implement this.
    fn collection_offer(&self, _id: &str) -> Result<Option<Value>> {
        Err(unavailable())
    }
    /// Validate the resolved preferences, including nested media and links.
    fn validate_trigger(&self, trigger: &Value) -> Result<()>;
}

/// Compare and write the draft, insert the release only if absent and
/// record the audit in one transaction. Discard on any read-set conflict.
#[derive(Debug)]
#[must_use]
pub struct Prepared {
    pub draft: Value,
    pub release: Value,
    pub response: Value,
}

/// Only a ready result may be committed. A draft continuation must first
/// render and validate the unsent announcement against the reviewed media.
#[must_use]
pub enum Review {
    Ready(Box<Prepared>),
    Draft(Box<Draft>),
}

pub struct Draft {
    record: Prepared,
    request: announcement::Request,
}

impl Draft {
    pub fn request(&self) -> &announcement::Request {
        &self.request
    }
    pub fn outputs(&self) -> &[Value] {
        self.record.release["outputs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn finish(
        mut self,
        view: &impl Studio,
        ctx: announcement::Context<'_>,
        host: &impl announcement::Documents,
        staged: announcement::Staged,
    ) -> Result<Prepared> {
        let release = &mut self.record.release;
        let previews = self
            .request
            .freeze_unsent(view, ctx, host, staged, release)?;
        self.record.response["release"]["announcementPreviews"] = json!(previews);
        bounded(release)?;
        Ok(self.record)
    }
}

fn bounded(release: &Value) -> Result<()> {
    if serde_json::to_vec(release)
        .map_err(|_| unavailable())?
        .len()
        > 300000
    {
        return Err(issue(
            "preparation_too_large",
            "Split this release into smaller batches before reviewing publication.",
        ));
    }
    Ok(())
}

/// A host must opt in to the additional destination review protocol.
/// Existing callers keep the original exhaustive Review contract.
#[must_use]
pub enum ReviewWithTargets {
    Untargeted(Review),
    Targeted(Box<targets::Targeted>),
}

pub fn prepare(
    view: &impl Studio,
    request: &Request,
    review_id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &impl Evidence,
) -> Result<Review> {
    match plan(view, request, review_id, at, ctx, host, None)? {
        ReviewWithTargets::Untargeted(review) => Ok(review),
        ReviewWithTargets::Targeted(_) => Err(unavailable()),
    }
}

/// Prepare the same native review with support for authored destination
/// bindings. The renderer runs locally. No provider may be contacted.
pub fn prepare_with_targets(
    view: &impl Studio,
    request: &Request,
    review_id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &impl Evidence,
    documents: &impl announcement::Documents,
) -> Result<ReviewWithTargets> {
    plan(view, request, review_id, at, ctx, host, Some(documents))
}

fn plan(
    view: &impl Studio,
    request: &Request,
    review_id: &str,
    at: &str,
    ctx: Context<'_>,
    host: &impl Evidence,
    documents: Option<&dyn announcement::Documents>,
) -> Result<ReviewWithTargets> {
    if request.route() != Route::Review
        || !matches!(
            http::plan(view, request, review_id, at)?,
            Plan::ReleaseReview
        )
    {
        return Err(Error::InvalidInput.into());
    }
    identifier(review_id)?;
    let body = request.body();
    let mut draft = get_current(view, request.id())?;
    let creator = view.scope().creator;
    if wrong_home(view, &draft)
        || wrong_home(view, ctx.creator)
        || (ctx.creator["creatorId"] != creator && ctx.creator["id"] != creator)
        || ctx.creator.get("id").is_some_and(|id| id != creator)
    {
        return Err(Error::AccessDenied.into());
    }
    if body["expectedRevision"].as_u64() != Some(revision(&draft["revision"])?) {
        return Err(issue(
            "revision_conflict",
            "The preparation changed. Save and review its current values.",
        ));
    }
    if draft["state"] != "draft" {
        return Err(conflict());
    }
    validation::draft(&draft)?;
    let action = body["action"]
        .as_str()
        .filter(|a| matches!(*a, "publish" | "schedule"))
        .ok_or_else(|| invalid("Choose a release action."))?;
    let hierarchy = hierarchy::digest(view, host, &draft)?;
    eligibility::ready(&draft)?;
    let selected = eligibility::select(host, &draft, action, at, documents.is_some())?;
    let offer_fingerprint = offer::capture(view, host, &draft)?;
    if ctx.rules_revision.is_null() {
        return Err(unavailable());
    }
    if view.release(review_id)?.is_some() {
        return Err(conflict());
    }
    let announce = &draft["settings"]["announce"];
    if ctx.destinations.iter().any(|d| wrong_home(view, d)) {
        return Err(unavailable());
    }
    let targeted = announce["mode"] != "off" && !list(&announce["destinationIds"])?.is_empty();
    let mut trigger = trigger::draft(announce, ctx.destinations).map_err(|failure| {
        if targeted && failure.code == "destination_unavailable" {
            invalid("Rebind the unavailable announcement destination.")
        } else {
            failure
        }
    })?;
    trigger["behaviour"] = json!(if !targeted {
        "off"
    } else if announce["mode"] == "draft" {
        "draft"
    } else {
        "automatic"
    });
    host.validate_trigger(&trigger)?;
    let mut release = json!({"id":review_id,"draftId":request.id(),"creatorId":creator,"actorId":request.actor(),
        "revision":draft["revision"],"reviewId":review_id,"state":"prepared",
        "creatorFingerprint":fingerprint(ctx.creator),"blockRulesRevision":ctx.rules_revision,
        "createdAt":at,"completed":[],"hierarchyFingerprint":hierarchy,"connected":[],
        "announcementTrigger":trigger,"announcementMedia":{"initial":{},"follow_up":{}},
        "announcementMediaFiles":[],"announcementMediaSources":{}});
    if let Some(digest) = offer_fingerprint {
        release["offerFingerprint"] = json!(digest);
    }
    if ctx.activation {
        release["announcementActivationProtocol"] = json!(1);
    }
    let mut summary =
        json!({"id":review_id,"connected":[],"announcement":announce,"announcementPreviews":[]});
    if let Some(instant) = draft["settings"]["releaseTime"].get("instant") {
        summary["scheduledAt"] = instant.clone();
        release["scheduledAt"] = instant.clone();
    }
    let basis = targeted.then(|| targets::Basis::new(view, &ctx, &fingerprint(&draft)));
    let output = works::collect(view, host, &draft, &body["recipes"], selected)?;
    draft["previews"] = json!(output.relationships);
    release["outputs"] = json!(output.outputs);
    release["fullOutputs"] = json!(output.full);
    release["previousExposure"] = json!(output.previous);
    release["publicationFingerprints"] = output.publications;
    summary["outputs"] = json!(output.summaries);
    let mut response = review_snapshot(view, draft, review_id, action, at)?.result;
    release["fingerprint"] = response["review"]["fingerprint"].clone();
    bounded(&release)?;
    let pending = if !targeted && summary["announcement"]["mode"] == "draft" {
        Some(announcement::for_release(view, &response, at)?)
    } else {
        None
    };
    response["release"] = summary;
    let record = Prepared {
        draft: response["draft"].clone(),
        release,
        response,
    };
    if let Some(basis) = basis {
        let plan = targets::prepare(view, record, basis, ctx, documents.ok_or_else(unavailable)?)?;
        return Ok(ReviewWithTargets::Targeted(Box::new(plan)));
    }
    Ok(ReviewWithTargets::Untargeted(match pending {
        Some(request) => Review::Draft(Box::new(Draft { record, request })),
        None => Review::Ready(Box::new(record)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_limit_includes_multibyte_content_and_private_evidence() {
        let mut release = json!({"outputs":[],"announcementMediaFiles":[{"privateKey":"🖼"}]});
        let envelope = serde_json::to_vec(&release).unwrap().len();
        let key = "🖼".to_owned() + &"a".repeat(300_000 - envelope);
        release["announcementMediaFiles"][0]["privateKey"] = json!(key);
        assert_eq!(bounded(&release), Ok(()));
        release["announcementMediaFiles"][0]["privateKey"] = json!(key + "a");
        assert_eq!(bounded(&release).unwrap_err().code, "preparation_too_large");
    }
}
