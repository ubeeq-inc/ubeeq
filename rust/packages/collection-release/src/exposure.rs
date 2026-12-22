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
    let result = evaluate(
        release,
        requirements,
        observations,
        &json!({"mode":"all_required"}),
        &[],
        now,
    )
    .map_err(|_| INVALID)?;
    let confirmed: HashSet<_> = result.confirmed_result_ids.into_iter().collect();
    let observed: HashMap<_, _> = observations
        .iter()
        .filter(|o| o["releaseId"] == release)
        .filter_map(|o| Some((o["resultId"].as_str()?, &o["evidence"]["reference"])))
        .collect();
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
        if !confirmed.contains(id)
            || !(prior.contains(work) || reserved.as_ref().is_some_and(|ids| ids.contains(work)))
        {
            continue;
        }
        let revision = field(req, "contentRevision").map_err(|_| INVALID)?;
        let key = destination_key(&req["target"]).map_err(|_| INVALID)?;
        if seen.insert((work, key.clone(), revision)) {
            let reference = observed.get(id).and_then(|r| r.as_str()).ok_or(INVALID)?;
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
