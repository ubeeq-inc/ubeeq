use super::*;
use std::collections::{BTreeMap, BTreeSet};

const BAD: Error = problem(
    Kind::PreflightBlocked,
    "This gallery ordering request is not supported.",
);
const LINK: Error = problem(
    Kind::PreflightBlocked,
    "A selected publication is no longer available in this account.",
);
const WORK: Error = problem(
    Kind::PreflightBlocked,
    "A selected Work is no longer available.",
);
const PUBLISH: Error = problem(
    Kind::PreflightBlocked,
    "A batch publication is not live yet. Complete its publishing request before retrying gallery ordering.",
);
const FAILED: Error = problem(
    Kind::PreflightBlocked,
    "A batch publication update failed. Retry gallery ordering after resolving that update; no artwork will be resubmitted.",
);

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Readiness {
    Waiting {
        reason: &'static str,
    },
    Ready {
        gallery: String,
        requested: Vec<String>,
    },
}
fn one<'a>(rows: &'a [Value], field: &str, desired: &str, error: Error) -> Result<&'a Value> {
    let mut matches = rows.iter().filter(|v| v[field] == desired);
    let value = matches.next().ok_or(error)?;
    if matches.next().is_some() {
        return Err(error);
    }
    Ok(value)
}
fn stamp(row: &Value) -> Result<(&str, &str)> {
    Ok((
        row["createdAt"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(BAD)?,
        row["externalSyncJobId"].as_str().ok_or(BAD)?,
    ))
}

/// Recheck every referenced Work, publication, remote link and prerequisite
/// on a fresh host snapshot. These checks do not replace live authorization.
pub fn readiness(
    scope: Scope<'_>,
    job: &Value,
    inventory: Inventory<'_>,
    links: &[Value],
) -> Result<Readiness> {
    if !scope.valid()
        || job["type"] != "gallery_order"
        || !pending(job)
        || !scope.job(job)
        || job["externalAccountId"] != scope.account
    {
        return Err(BAD);
    }
    let p = &job["payload"];
    let current = stamp(job)?;
    if p["creatorId"] != scope.creator {
        return Err(BAD);
    }
    let gallery_id = p["galleryId"].as_str().filter(|s| id(s, 200)).ok_or(BAD)?;
    let ids = p["publicationIds"]
        .as_array()
        .filter(|a| (2..=500).contains(&a.len()))
        .ok_or(BAD)?;
    let work_ids = p["workIds"]
        .as_array()
        .filter(|a| a.len() == ids.len())
        .ok_or(BAD)?;
    let gallery = one(
        inventory.galleries,
        "externalCollectionExternalId",
        gallery_id,
        BAD,
    )?;
    if !scope.contains(gallery)
        || gallery["syncStatus"] == "missing"
        || !gallery["name"]
            .as_str()
            .is_some_and(|v| !crate::trim(v).is_empty())
    {
        return Err(problem(
            Kind::PreflightBlocked,
            "The gallery is no longer available.",
        ));
    }
    if featured(gallery)
        && !matches!(
            p["featuredOrderMode"].as_str(),
            Some("manual_v1" | "verified_v1")
        )
    {
        return Err(problem(
            Kind::PreflightBlocked,
            "Featured requires a new ordering request. Historical Featured jobs remain disabled.",
        ));
    }
    let deps = p["dependencyJobIds"].as_array().ok_or(BAD)?;
    let mut remaining = BTreeSet::new();
    for d in deps {
        if !remaining.insert(d.as_str().filter(|v| id(v, 1024)).ok_or(BAD)?) {
            return Err(BAD);
        }
    }
    let mut active = BTreeSet::new();
    let mut latest = BTreeMap::<&str, &str>::new();
    let mut failed = Vec::new();
    let mut seen = BTreeSet::new();
    let mut waiting = false;
    let mut previous = p
        .get("previousGalleryOrderId")
        .map(|v| v.as_str().filter(|v| id(v, 1024)).ok_or(BAD))
        .transpose()?;
    if previous == Some(current.1) {
        return Err(BAD);
    }
    for v in inventory.jobs {
        if !scope.job(v) {
            continue;
        }
        let key = v["externalSyncJobId"].as_str().ok_or(BAD)?;
        if !seen.insert(key) {
            return Err(BAD);
        }
        if key == current.1 {
            continue;
        }
        if v["type"] == "gallery_order" && v["payload"]["galleryId"] == gallery_id {
            let prior = previous == Some(key);
            if prior {
                previous = None;
            }
            waiting |= pending(v) && (prior || stamp(v)? < current);
        }
        if !write(v) {
            continue;
        }
        let Some(publication) = v["payload"]["externalPublicationId"].as_str() else {
            continue;
        };
        if pending(v) {
            active.insert(publication);
        }
        if v["status"] == "successful" {
            let at = stamp(v)?.0;
            let prev = latest.entry(publication).or_insert(at);
            *prev = (*prev).max(at);
        }
        if remaining.remove(key) {
            if !ids.iter().any(|id| id == publication) {
                return Err(BAD);
            }
            if v["status"] != "successful" {
                failed.push((publication, stamp(v)?.0))
            }
        }
    }
    if !remaining.is_empty() || previous.is_some() {
        return Err(BAD);
    }
    let mut requested = vec![];
    let mut remote_ids = BTreeSet::new();
    for (index, publication_id) in ids.iter().enumerate() {
        let pub_id = publication_id
            .as_str()
            .filter(|s| id(s, 1024))
            .ok_or(LINK)?;
        let publication = one(inventory.publications, "publicationId", pub_id, LINK)?;
        let work_id = work_ids[index]
            .as_str()
            .filter(|s| id(s, 1024))
            .ok_or(WORK)?;
        if !scope.contains(publication)
            || publication["creatorId"] != scope.creator
            || publication["integrationAccountId"] != scope.account
            || publication["destination"] != "deviantart"
            || publication["workId"] != work_id
            || publication["status"] == "removed"
        {
            return Err(LINK);
        }
        let work = one(inventory.works, "workId", work_id, WORK)?;
        if !scope.contains(work)
            || work["creatorId"] != scope.creator
            || work["status"] == "deleted"
        {
            return Err(WORK);
        }
        if active.contains(pub_id) {
            return Ok(Readiness::Waiting {
                reason: "Waiting for batch publication updates to complete.",
            });
        }
        if failed.iter().any(|(pub_ref, at)| {
            *pub_ref == pub_id && latest.get(pub_id).is_none_or(|later| later <= at)
        }) {
            return Err(FAILED);
        }
        let link = one(links, "externalPublicationId", pub_id, PUBLISH)?;
        let remote = link["externalContentId"]
            .as_str()
            .filter(|s| id(s, 200) && !s.starts_with("pending:") && !s.starts_with("stash:"))
            .ok_or(PUBLISH)?;
        if !scope.contains(link)
            || link.get("platform").is_some_and(|v| v != "deviantart")
            || link.get("assetId").is_some_and(|v| v != work_id)
            || publication["status"] != "live"
            || publication.get("remoteId").is_some_and(|v| v != remote)
            || link["syncStatus"] != "active"
        {
            return Err(PUBLISH);
        }
        if !remote_ids.insert(remote.to_lowercase()) {
            return Err(problem(
                Kind::PreflightBlocked,
                "Selected publications point to the same DeviantArt deviation.",
            ));
        }
        requested.push(remote.to_owned());
    }
    if waiting {
        return Ok(Readiness::Waiting {
            reason: "Waiting for the previous gallery ordering request.",
        });
    }
    Ok(Readiness::Ready {
        gallery: gallery_id.into(),
        requested,
    })
}

/// Compute the full expected order for a supplied complete inventory.
/// Only selected slots may change. Keep the provider's observed casing.
pub fn ordered_gallery(current: &[String], requested: &[String]) -> Result<Vec<String>> {
    let desired: BTreeSet<_> = requested.iter().map(|id| id.to_lowercase()).collect();
    let existing: BTreeMap<_, _> = current.iter().map(|id| (id.to_lowercase(), id)).collect();
    if existing.len() != current.len() || desired.len() != requested.len() {
        return Err(problem(
            Kind::InvalidResponse,
            "Duplicate gallery entries prevent verifying its order.",
        ));
    }
    let mut order = requested.iter();
    let mut result = Vec::with_capacity(current.len());
    for item in current {
        if desired.contains(&item.to_lowercase()) {
            let next = order.next().ok_or(BAD)?;
            let exact = existing.get(&next.to_lowercase()).ok_or_else(|| {
                problem(
                    Kind::TemporarilyUnavailable,
                    "Waiting for all selected publications to appear in this gallery.",
                )
            })?;
            result.push((*exact).clone());
        } else {
            result.push(item.clone());
        }
    }
    if order.next().is_some() {
        return Err(problem(
            Kind::TemporarilyUnavailable,
            "Waiting for all selected publications to appear in this gallery.",
        ));
    }
    Ok(result)
}
