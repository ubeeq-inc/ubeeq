//! Prepare current image collections using a trusted tenant catalogue.
//! Private object writes precede the final revision checks. A failed read
//! or stale result is not evidence that any prior object write disappeared.
use super::*;
use std::collections::HashSet;

/// The host binds these operations to one tenant and Creator. All policy
/// decisions must be current. Object puts must tolerate replay of the same
/// key and checksum and account for ambiguous outcomes in durable storage.
pub trait Catalogue {
    fn tenant(&self) -> &str;
    fn owner(&self) -> &str;
    /// Require an active Creator without a deletion marker and the current
    /// destination policy's approval for the bound owner.
    fn creator_allowed(&mut self) -> Result<bool>;
    fn collections(&mut self) -> Result<Vec<V>>;
    fn members(&mut self, collection: &str) -> Result<Vec<V>>;
    fn work(&mut self, id: &str) -> Result<Option<V>>;
    fn allowed(&mut self, work: &V) -> Result<bool>;
    fn assets(&mut self, id: &str) -> Result<Vec<V>>;
    fn read_source(&mut self, asset: &V) -> Result<Vec<u8>>;
    fn put_private(&mut self, object: &V, body: &[u8]) -> Result<()>;
}

fn revision(row: &V) -> V {
    if row["revision"].is_null() {
        json!(0)
    } else {
        row["revision"].clone()
    }
}
struct Images {
    work: V,
    sources: Vec<V>,
}
fn content_revision(roots: &[&V], images: &[Images]) -> String {
    let collections: Vec<_> = roots
        .iter()
        .map(|c| {
            json!([
                c["collectionId"],
                revision(c),
                c["title"],
                c["description"],
                c["volumeIds"]
            ])
        })
        .collect();
    let works: Vec<_> = images
        .iter()
        .map(|Images { work, sources }| {
            let files: Vec<_> = sources
                .iter()
                .map(|a| {
                    json!([
                        a["assetId"],
                        a["checksumSha256"],
                        a["mimeType"],
                        a["originalFilename"],
                        a["storage"]
                    ])
                })
                .collect();
            json!([work["workId"], work["revision"], work["title"], files])
        })
        .collect();
    key(json!({"collections":collections,"works":works}))
}
fn ready(assets: Vec<V>) -> Vec<V> {
    assets
        .into_iter()
        .filter(|a| a["kind"] == "image" && a["status"] == "ready" && a["deletedAt"].is_null())
        .collect()
}
fn bindings(sources: &[V]) -> String {
    let rows: Vec<_> = sources
        .iter()
        .map(|a| json!([a["assetId"], a["checksumSha256"], a["storage"]]))
        .collect();
    V::Array(rows).to_string()
}

fn capture(store: &mut impl Catalogue, roots: &[&V]) -> Result<Vec<Images>> {
    let mut seen = HashSet::new();
    let mut images = vec![];
    for root in roots {
        let mut members = store.members(string(&root["collectionId"])?)?;
        for m in &members {
            if !m["position"].is_number() {
                return Err(Error::InvalidRecord);
            }
        }
        members.sort_by(|a, b| {
            a["position"]
                .as_f64()
                .partial_cmp(&b["position"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for m in members {
            let id = string(&m["workId"])?;
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let work = store.work(id)?.ok_or(Error::WorkUnavailable)?;
            if work["workId"] != id
                || work["creatorId"] != store.owner()
                || !work["deletedAt"].is_null()
                || work["kind"] != "image"
                || !store.allowed(&work)?
            {
                return Err(Error::WorkUnavailable);
            }
            let sources = ready(store.assets(id)?);
            if sources.is_empty() {
                return Err(Error::ImageUnavailable);
            }
            images.push(Images { work, sources });
        }
    }
    Ok(images)
}
fn stage(store: &mut impl Catalogue, images: &[Images]) -> Result<Vec<V>> {
    let mut assets = vec![];
    for Images { work, sources } in images {
        for source in sources {
            let asset_id = string(&source["assetId"])?;
            let mime = string(&source["mimeType"])?;
            let bytes = store.read_source(source)?;
            let checksum = digest(&bytes);
            let suffix = digest(format!("{asset_id}:{checksum}").as_bytes());
            let path = format!(
                "cells/{}/creators/{}/uploads/commerce-source-{suffix}",
                store.tenant(),
                store.owner()
            );
            let object = json!({
                "bucket":store.tenant(),"key":path,"versionId":checksum,"scope":"private",
                "contentType":mime,"byteLength":bytes.len(),"checksum":checksum
            });
            store.put_private(&object, &bytes)?;
            let mut label = work["title"]
                .as_str()
                .ok_or(Error::InvalidRecord)?
                .to_owned();
            if sources.len() > 1
                && let Some(name) = source["originalFilename"]
                    .as_str()
                    .filter(|s| !s.is_empty())
            {
                label.push_str(" · ");
                label.push_str(name);
            }
            assets.push(json!({
                "label":label,"contentType":mime,"byteLength":bytes.len(),"checksum":checksum,
                "objectId":object.to_string(),"state":"available","publicPreview":false,
                "source":{"workId":work["workId"],"assetId":asset_id,"checksum":checksum}
            }));
        }
    }
    Ok(assets)
}
fn recheck(store: &mut impl Catalogue, roots: &[&V], images: &[Images]) -> Result<()> {
    let current = store.collections()?;
    for root in roots {
        if !current
            .iter()
            .any(|c| c["collectionId"] == root["collectionId"] && revision(c) == revision(root))
        {
            return Err(Error::StaleCollection);
        }
    }
    for Images { work, sources } in images {
        let id = string(&work["workId"])?;
        let latest = store.work(id)?.ok_or(Error::StaleWork)?;
        if latest["workId"] != id
            || latest["creatorId"] != store.owner()
            || latest["revision"] != work["revision"]
            || !latest["deletedAt"].is_null()
            || !store.allowed(&latest)?
            || bindings(&ready(store.assets(id)?)) != bindings(sources)
        {
            return Err(Error::StaleWork);
        }
    }
    Ok(())
}

/// Default collection source for one-time purchases. Billing offers use
/// their own provider. A matching revision skips all byte reads and puts.
pub fn prepare(store: &mut impl Catalogue, offer: &V) -> Result<Option<V>> {
    if !offer["billing"].is_null() {
        return Ok(None);
    }
    if offer["ownerId"] != store.owner()
        || [store.tenant(), store.owner()]
            .iter()
            .any(|s| s.is_empty() || s.contains(['/', '\\']) || matches!(*s, "." | ".."))
    {
        return Err(Error::ForeignScope);
    }
    if !store.creator_allowed()? {
        return Err(Error::CollectionUnavailable);
    }
    let all = store.collections()?;
    let explicit = !offer["collectionRoots"].is_null();
    let ids = if explicit {
        array(&offer["collectionRoots"])?.to_vec()
    } else {
        array(&offer["benefits"])?
            .iter()
            .find(|b| b["type"] == "gallery")
            .map(|b| vec![b["resourceId"].clone()])
            .unwrap_or_default()
    };
    if ids.is_empty() {
        return Ok(None);
    }
    let mut roots = vec![];
    for id in &ids {
        let Some(root) = all.iter().find(|c| c["collectionId"] == *id) else {
            if !explicit {
                return Ok(None);
            }
            return Err(Error::CollectionUnavailable);
        };
        roots.push(root)
    }
    let images = capture(store, &roots)?;
    let revision = content_revision(&roots, &images);
    if offer["contentSourceRevision"] == revision {
        return Ok(None);
    }
    let assets = stage(store, &images)?;
    recheck(store, &roots, &images)?;
    Ok(Some(json!({
        "revision":revision,"collectionRoots":ids,"galleryIds":ids,
        "title":roots[0]["title"],"description":roots[0]["description"].as_str().unwrap_or(""),"assets":assets
    })))
}
