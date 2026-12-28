//! Pure baseline proposals. Check that the release, requirements, baseline
//! and observations belong to the same authorized scope before calling.
//! Persist by revision with the release and its audit in one commit.
use crate::plans::PlanError;
use crate::{destination_key, evaluate, field, identity};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

const INVALID: PlanError = PlanError {
    code: "INVALID_INPUT",
    message: "Invalid collection release input.",
};
const CONFLICT: PlanError = PlanError {
    code: "GENERATION_CONFLICT",
    message: "The release baseline changed. Reload and retry the same operation.",
};
const MAX: u64 = 9_007_199_254_740_991;

fn validate(baseline: &Value, expected: u64, release: &str) -> Result<(), PlanError> {
    for key in ["tenantId", "creatorId", "collectionId"] {
        field(baseline, key).map_err(|_| INVALID)?;
    }
    identity(release).map_err(|_| INVALID)?;
    if baseline["schemaVersion"] != 1
        || expected > MAX
        || baseline["revision"].as_u64() != Some(expected)
    {
        return Err(CONFLICT);
    }
    if baseline["initialized"] != true {
        return Err(PlanError {
            code: "REVIEW_REQUIRED",
            message: "Reconcile existing published content before enabling collection automation.",
        });
    }
    Ok(())
}

fn reservation<'a>(baseline: &'a Value, release: &str) -> Result<Option<&'a Value>, PlanError> {
    let mut selected = None;
    for row in baseline["reservations"].as_array().ok_or(INVALID)? {
        if field(row, "releaseId").map_err(|_| INVALID)? == release
            && selected.replace(row).is_some()
        {
            return Err(INVALID);
        }
    }
    Ok(selected)
}

fn members<'a>(row: &'a Value, key: &str) -> Result<HashSet<&'a str>, PlanError> {
    row[key]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|v| identity(v.as_str().ok_or(INVALID)?).map_err(|_| INVALID))
        .collect()
}

fn clear_claim(next: &mut Value, release: &str) -> Result<(), PlanError> {
    if next["initialClaimReleaseId"] == release {
        next.as_object_mut()
            .ok_or(INVALID)?
            .remove("initialClaimReleaseId");
    }
    Ok(())
}

/// Build the initial baseline from the same inventory and time used for
/// observation. Existing history requires a complete, nonempty proof.
/// An incomplete baseline retains confirmed evidence but cannot be reserved.
pub fn initialize(
    tenant: &str,
    creator: &str,
    collection: &str,
    has_history: bool,
    requirements: &[Value],
    observations: &[Value],
    now: OffsetDateTime,
) -> Result<Value, PlanError> {
    for id in [tenant, creator, collection] {
        identity(id).map_err(|_| INVALID)?;
    }
    let confirmed = confirmed_copies("baseline", requirements, observations, now)?;
    let mut works = Vec::new();
    let mut seen = HashSet::new();
    let mut keys = HashSet::new();
    let mut evidence = Vec::new();
    for row in requirements {
        let id = field(row, "resultId").map_err(|_| INVALID)?;
        let Some(reference) = confirmed.get(id) else {
            continue;
        };
        let work = field(row, "workId").map_err(|_| INVALID)?;
        if seen.insert(work) {
            works.push(work);
        }
        let revision = field(row, "contentRevision").map_err(|_| INVALID)?;
        let target = destination_key(&row["target"]).map_err(|_| INVALID)?;
        // Recording exposure later must be able to identify the first proof
        // without discarding another confirmed publication's receipt.
        if !keys.insert((work, target.clone(), revision)) {
            return Err(INVALID);
        }
        evidence.push(json!({
            "workId": work,
            "destinationKey": target,
            "contentRevision": revision,
            "evidenceReference": reference
        }));
    }
    let mut baseline = json!({
        "tenantId":tenant, "creatorId":creator, "collectionId":collection,
        "schemaVersion":1,"revision":0,
        "initialized":!has_history || (!works.is_empty() && confirmed.len()==requirements.len()),
        "releasedWorkIds":works,"evidence":evidence,"reservations":[]
    });
    if !works.is_empty() {
        baseline["initialReleaseId"] = json!("historical-baseline");
    }
    Ok(baseline)
}

fn confirmed_copies<'a>(
    release: &str,
    requirements: &'a [Value],
    observations: &'a [Value],
    now: OffsetDateTime,
) -> Result<HashMap<&'a str, &'a str>, PlanError> {
    let result = evaluate(
        release,
        requirements,
        observations,
        &json!({"mode":"all_required"}),
        &[],
        now,
    )
    .map_err(|_| INVALID)?;
    let ids: HashSet<_> = result.confirmed_result_ids.into_iter().collect();
    let mut confirmed = HashMap::new();
    for o in observations.iter().filter(|o| o["releaseId"] == release) {
        if let Some(id) = o["resultId"].as_str()
            && ids.contains(id)
        {
            let reference = o["evidence"]["reference"].as_str().ok_or(INVALID)?;
            if confirmed.insert(id, reference).is_some() {
                return Err(INVALID);
            }
        }
    }
    Ok(confirmed)
}

/// Propose an ordered reservation using the public collection claim contract.
/// Pass component revisions only for versioned Work subjects. An overlapping
/// claim must wait in full. A replay returns the original reservation.
pub fn reserve(
    baseline: &Value,
    expected_revision: u64,
    release: &str,
    requested: &[&str],
    revisions: &[(&str, &str)],
) -> Result<Value, PlanError> {
    validate(baseline, expected_revision, release)?;
    let mut scope = HashSet::new();
    for &work in requested {
        identity(work).map_err(|_| INVALID)?;
        if !scope.insert(work) {
            return Err(PlanError {
                code: "INVALID_INPUT",
                message: "Release work scope must be unique.",
            });
        }
    }
    if let Some(prior) = reservation(baseline, release)? {
        if !matches!(prior["kind"].as_str(), Some("initial" | "additions"))
            || members(prior, "workIds")?.is_empty()
        {
            return Err(INVALID);
        }
        return Ok(json!({"state":"reserved","reservation":prior,"baseline":baseline}));
    }
    if let Some(owner) = baseline.get("initialClaimReleaseId") {
        let owner = identity(owner.as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if owner != release {
            return Ok(json!({"state":"waiting","blockingReleaseIds":[owner],"baseline":baseline}));
        }
    }
    let prior = members(baseline, "releasedWorkIds")?;
    let mut recorded = HashSet::new();
    for row in baseline["evidence"].as_array().ok_or(INVALID)? {
        recorded.insert((
            field(row, "workId").map_err(|_| INVALID)?,
            field(row, "contentRevision").map_err(|_| INVALID)?,
        ));
    }
    let mut updated = HashSet::new();
    for &(work, version) in revisions {
        identity(work).map_err(|_| INVALID)?;
        identity(version).map_err(|_| INVALID)?;
        if !recorded.contains(&(work, version)) {
            updated.insert(work);
        }
    }
    // Work order follows the request, including when a later component
    // is the one which makes an earlier Work eligible again.
    let selected: Vec<_> = requested
        .iter()
        .copied()
        .filter(|work| !prior.contains(work) || updated.contains(work))
        .collect();
    if selected.is_empty() {
        return Ok(json!({"state":"noop","baseline":baseline}));
    }
    let candidates: HashSet<_> = selected.iter().copied().collect();
    let mut blocked = vec![];
    for row in baseline["reservations"].as_array().ok_or(INVALID)? {
        if !members(row, "workIds")?.is_disjoint(&candidates) {
            blocked.push(field(row, "releaseId").map_err(|_| INVALID)?);
        }
    }
    if !blocked.is_empty() {
        return Ok(json!({"state":"waiting","blockingReleaseIds":blocked,"baseline":baseline}));
    }
    if expected_revision == MAX {
        return Err(CONFLICT);
    }
    let mut next = baseline.clone();
    let kind = if prior.is_empty() && baseline["initialReleaseId"].is_null() {
        next["initialClaimReleaseId"] = json!(release);
        "initial"
    } else {
        "additions"
    };
    next["revision"] = json!(expected_revision + 1);
    let claim = json!({"releaseId":release,"kind":kind,"workIds":selected});
    next["reservations"]
        .as_array_mut()
        .ok_or(INVALID)?
        .push(claim.clone());
    Ok(json!({"state":"reserved","reservation":claim,"baseline":next}))
}

/// Record every confirmed copy in the reserved or previously released
/// scope, even when other destinations are pending. Existing proof wins
/// on replay. This function never frees outstanding reservations.
pub fn record(
    baseline: &Value,
    expected_revision: u64,
    release: &str,
    requirements: &[Value],
    observations: &[Value],
    now: OffsetDateTime,
) -> Result<Value, PlanError> {
    validate(baseline, expected_revision, release)?;
    let reserved = reservation(baseline, release)?
        .map(|r| members(r, "workIds"))
        .transpose()?;
    let prior = members(baseline, "releasedWorkIds")?;
    if reserved.is_none()
        && requirements
            .iter()
            .any(|r| !r["workId"].as_str().is_some_and(|w| prior.contains(w)))
    {
        return Err(PlanError {
            code: "GENERATION_CONFLICT",
            message: "Reserve this release before recording new exposure.",
        });
    }
    let confirmed = confirmed_copies(release, requirements, observations, now)?;
    let mut seen = HashSet::new();
    for row in baseline["evidence"].as_array().ok_or(INVALID)? {
        let key = (
            field(row, "workId").map_err(|_| INVALID)?,
            row["destinationKey"].as_str().ok_or(INVALID)?.to_owned(),
            field(row, "contentRevision").map_err(|_| INVALID)?,
        );
        if !seen.insert(key) {
            return Err(INVALID);
        }
    }
    let mut next = baseline.clone();
    let mut released = prior.clone();
    let mut changed = false;
    for req in requirements {
        let work = field(req, "workId").map_err(|_| INVALID)?;
        let id = field(req, "resultId").map_err(|_| INVALID)?;
        if !confirmed.contains_key(id)
            || !(prior.contains(work) || reserved.as_ref().is_some_and(|ids| ids.contains(work)))
        {
            continue;
        }
        let revision = field(req, "contentRevision").map_err(|_| INVALID)?;
        let key = destination_key(&req["target"]).map_err(|_| INVALID)?;
        if seen.insert((work, key.clone(), revision)) {
            let reference = confirmed.get(id).ok_or(INVALID)?;
            next["evidence"].as_array_mut().ok_or(INVALID)?.push(json!({
                "workId":work,"destinationKey":key,"contentRevision":revision,"evidenceReference":reference
            }));
            changed = true;
        }
        if released.insert(work) {
            next["releasedWorkIds"]
                .as_array_mut()
                .ok_or(INVALID)?
                .push(json!(work));
            changed = true;
        }
    }
    if changed {
        if expected_revision == MAX {
            return Err(CONFLICT);
        }
        next["revision"] = json!(expected_revision + 1);
        if next["initialReleaseId"].is_null() {
            next["initialReleaseId"] = json!(release);
        }
        clear_claim(&mut next, release)?;
    }
    Ok(next)
}

/// Free only this release's reservation, retaining all prior evidence.
/// First reconcile any ambiguous publication and call [record] with the
/// final observations. Repeating a completed finish leaves the row intact.
pub fn finish(baseline: &Value, expected_revision: u64, release: &str) -> Result<Value, PlanError> {
    validate(baseline, expected_revision, release)?;
    let mut next = baseline.clone();
    if reservation(baseline, release)?.is_some() {
        if expected_revision == MAX {
            return Err(CONFLICT);
        }
        next["revision"] = json!(expected_revision + 1);
        clear_claim(&mut next, release)?;
        next["reservations"]
            .as_array_mut()
            .ok_or(INVALID)?
            .retain(|r| r["releaseId"] != release);
    }
    Ok(next)
}
