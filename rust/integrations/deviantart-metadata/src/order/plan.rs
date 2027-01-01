use super::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const CHOOSE: Error = problem(
    Kind::InvalidInput,
    "Choose up to 500 publications and a valid ordering request.",
);
const ENTRY: Error = problem(
    Kind::InvalidInput,
    "Choose unique publications with valid gallery destinations.",
);
const PUBLICATION: Error = problem(
    Kind::InvalidInput,
    "A publication does not belong to the selected Work, Creator and DeviantArt account.",
);
const DEPENDENCY: Error = problem(
    Kind::InvalidInput,
    "A publication dependency does not belong to this ordering request.",
);
const GALLERY: Error = problem(
    Kind::InvalidInput,
    "Refresh galleries before requesting their order.",
);
const INVALID_DEPENDENCIES: Error =
    problem(Kind::InvalidInput, "Choose valid publication dependencies.");
const CONFLICT: Error = problem(
    Kind::Conflict,
    "This ordering request was already used for a different selection. Reopen review to submit a new order.",
);

#[derive(Debug, Serialize, PartialEq)]
pub struct Plan {
    pub id: String,
    pub payload: Value,
}

fn ids(v: &Value, error: Error) -> Result<Vec<&str>> {
    v.as_array()
        .filter(|v| v.len() <= 100)
        .ok_or(error)?
        .iter()
        .map(|v| v.as_str().filter(|v| id(v, 200)).ok_or(error))
        .collect()
}

fn index<'a>(values: &'a [Value], key: &str, error: Error) -> Result<BTreeMap<&'a str, &'a Value>> {
    let mut map = BTreeMap::new();
    for v in values {
        let k = v[key].as_str().filter(|v| id(v, 1024)).ok_or(error)?;
        if map.insert(k, v).is_some() {
            return Err(error);
        }
    }
    Ok(map)
}

struct Selection<'a> {
    work: &'a str,
    publication: &'a str,
    dependencies: Vec<&'a str>,
}

fn included<'a>(fields: &'a Value, scope: Scope<'_>) -> Result<(&'a str, &'a [Value], bool)> {
    if !scope.valid()
        || fields["externalAccountId"] != scope.account
        || fields.as_object().is_none_or(|fields| {
            fields.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "externalAccountId" | "entries" | "requestId" | "includeFeatured"
                )
            })
        })
    {
        return Err(CHOOSE);
    }
    let featured = match fields.get("includeFeatured") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| {
            problem(
                Kind::InvalidInput,
                "Choose a valid Featured ordering option.",
            )
        })?,
    };
    let request = fields["requestId"]
        .as_str()
        .filter(|s| id(s, 150))
        .ok_or(CHOOSE)?;
    let entries = fields["entries"]
        .as_array()
        .filter(|v| (1..=500).contains(&v.len()))
        .ok_or(CHOOSE)?;
    Ok((request, entries, featured))
}

/// Produce a deterministic plan for each gallery with at least two selected
/// publications. A successful empty list is a no-op. Validate the complete
/// selection, including skipped galleries and explicit dependencies, before
/// exposing any job. The host must bind the full reviewed request and actor
/// to the request ID and commit the plans under the same snapshot.
pub fn plan(scope: Scope<'_>, fields: &Value, inventory: Inventory<'_>) -> Result<Vec<Plan>> {
    let (request, entries, include_featured) = included(fields, scope)?;
    let works = index(inventory.works, "workId", PUBLICATION)?;
    let publications = index(inventory.publications, "publicationId", PUBLICATION)?;
    let galleries = index(inventory.galleries, "externalCollectionExternalId", GALLERY)?;
    let jobs = index(inventory.jobs, "externalSyncJobId", DEPENDENCY)?;
    let mut groups = BTreeMap::<&str, Vec<usize>>::new();
    let mut order = Vec::new();
    let mut selected = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for entry in entries {
        if entry.as_object().is_none_or(|v| {
            v.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "workId" | "publicationId" | "galleryIds" | "dependencyJobIds"
                )
            })
        }) {
            return Err(ENTRY);
        }
        let work = entry["workId"]
            .as_str()
            .filter(|v| id(v, 1024))
            .ok_or(ENTRY)?;
        let publication = entry["publicationId"]
            .as_str()
            .filter(|v| id(v, 1024))
            .ok_or(ENTRY)?;
        let destinations = ids(&entry["galleryIds"], ENTRY)?;
        if !seen.insert(publication) {
            return Err(ENTRY);
        }
        let w = works.get(work).ok_or(PUBLICATION)?;
        let p = publications.get(publication).ok_or(PUBLICATION)?;
        if !scope.contains(w)
            || !scope.contains(p)
            || w["creatorId"] != scope.creator
            || w["status"] == "deleted"
            || p["workId"] != work
            || p["creatorId"] != scope.creator
            || p["destination"] != "deviantart"
            || p["integrationAccountId"] != scope.account
            || p["status"] == "removed"
        {
            return Err(PUBLICATION);
        }
        let dependencies = entry
            .get("dependencyJobIds")
            .map(|v| ids(v, INVALID_DEPENDENCIES))
            .transpose()?
            .unwrap_or_default();
        let mut included = BTreeSet::new();
        for destination in destinations {
            if !included.insert(destination) {
                continue;
            }
            let gallery = galleries.get(destination).ok_or(GALLERY)?;
            if !scope.contains(gallery)
                || gallery["syncStatus"] == "missing"
                || !gallery["name"]
                    .as_str()
                    .is_some_and(|v| !crate::trim(v).is_empty())
            {
                return Err(GALLERY);
            }
            if featured(gallery) && !include_featured {
                continue;
            }
            let members = groups.entry(destination).or_insert_with(|| {
                order.push(destination);
                vec![]
            });
            members.push(selected.len());
        }
        selected.push(Selection {
            work,
            publication,
            dependencies,
        });
    }
    for entry in &selected {
        for dependency in &entry.dependencies {
            let v = jobs.get(dependency).ok_or(DEPENDENCY)?;
            if !scope.job(v)
                || !write(v)
                || v["payload"]["externalPublicationId"] != entry.publication
            {
                return Err(DEPENDENCY);
            }
        }
    }
    let mut live = BTreeMap::<&str, Vec<(usize, &str)>>::new();
    let mut previous = BTreeMap::<&str, Vec<(&str, &str)>>::new();
    for (i, v) in inventory.jobs.iter().enumerate() {
        if !scope.job(v) {
            continue;
        }
        let job = v["externalSyncJobId"].as_str().ok_or(DEPENDENCY)?;
        if write(v)
            && pending(v)
            && let Some(p) = v["payload"]["externalPublicationId"].as_str()
        {
            live.entry(p).or_default().push((i, job));
        }
        if v["type"] == "gallery_order"
            && let Some(g) = v["payload"]["galleryId"].as_str()
            && groups.contains_key(g)
        {
            let at = v["createdAt"].as_str().ok_or(CONFLICT)?;
            previous.entry(g).or_default().push((at, job));
        }
    }
    let mut plans = vec![];
    for gallery_id in order {
        let group = &groups[gallery_id];
        if group.len() < 2 {
            continue;
        }
        let gallery = galleries[gallery_id];
        let picked: Vec<_> = group.iter().map(|&i| &selected[i]).collect();
        let pubs: Vec<_> = picked.iter().map(|s| s.publication).collect();
        let key = json!([scope.tenant, scope.account, request, gallery_id]).to_string();
        let job_id = format!("gallery-order:{}", digest(key.as_bytes()));
        if let Some(v) = jobs.get(job_id.as_str())
            && (!scope.job(v)
                || v["type"] != "gallery_order"
                || v["payload"]["creatorId"] != scope.creator
                || v["payload"]["galleryId"] != gallery_id
                || v["payload"]["publicationIds"] != json!(pubs))
        {
            return Err(CONFLICT);
        }
        let mut active: Vec<_> = pubs
            .iter()
            .flat_map(|p| live.get(p).into_iter().flatten().copied())
            .collect();
        active.sort_unstable_by_key(|(i, _)| *i);
        let mut seen = BTreeSet::new();
        let dependencies: Vec<_> = active
            .into_iter()
            .map(|(_, id)| id)
            .chain(picked.iter().flat_map(|p| p.dependencies.iter().copied()))
            .filter(|v| seen.insert(*v))
            .collect();
        let mut payload = json!({"creatorId":scope.creator,"dependencyJobIds":dependencies,
            "workIds":picked.iter().map(|p|p.work).collect::<Vec<_>>(),"galleryId":gallery_id,
            "galleryLabel":gallery["name"],"publicationIds":pubs,"requestId":request});
        if featured(gallery) {
            payload["featuredOrderMode"] = json!("verified_v1")
        }
        if let Some((_, id)) = previous
            .get(gallery_id)
            .into_iter()
            .flatten()
            .filter(|(_, id)| *id != job_id)
            .min_by(|a, b| b.0.cmp(a.0))
        {
            payload["previousGalleryOrderId"] = json!(id)
        }
        plans.push(Plan {
            id: job_id,
            payload,
        });
    }
    Ok(plans)
}
