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

    /// Return the immutable version accepted by storage. Content-addressed
    /// catalogues retain their checksum version. Provider-versioned stores
    /// must override this method and return the actual receipt on replay too.
    fn put_private_version(&mut self, _asset_id: &str, object: &V, body: &[u8]) -> Result<String> {
        self.put_private(object, body)?;
        Ok(string(&object["versionId"])?.to_owned())
    }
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

fn capture(
    store: &mut impl Catalogue,
    roots: &[&V],
    reviewed: Option<&[V]>,
) -> Result<Vec<Images>> {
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
        if let Some(reviewed) = reviewed {
            let expected = reviewed
                .iter()
                .find(|r| r["collectionId"] == root["collectionId"])
                .ok_or(Error::StaleCollection)?;
            if expected["revision"] != revision(root)
                || expected["workIds"]
                    != V::Array(members.iter().map(|m| m["workId"].clone()).collect())
            {
                return Err(Error::StaleCollection);
            }
        }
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
fn stage<C: Catalogue>(
    store: &mut C,
    images: &[Images],
    mut save: impl FnMut(&mut C, V, V, Vec<u8>) -> Result<V>,
) -> Result<Vec<V>> {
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
            let input = json!({
                "label":label,"contentType":mime,"byteLength":bytes.len(),"checksum":checksum,
                "objectId":object.to_string(),"state":"available","publicPreview":false,
                "source":{"workId":work["workId"],"assetId":asset_id,"checksum":checksum}
            });
            assets.push(save(store, input, object, bytes)?);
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
    let images = capture(store, &roots, None)?;
    let revision = content_revision(&roots, &images);
    if offer["contentSourceRevision"] == revision {
        return Ok(None);
    }
    let assets = stage(store, &images, |store, mut input, mut object, bytes| {
        let version =
            store.put_private_version(string(&input["source"]["assetId"])?, &object, &bytes)?;
        if version.trim().is_empty() || version.trim() != version || version == "null" {
            return Err(Error::Storage);
        }
        object["versionId"] = V::String(version);
        input["objectId"] = V::String(object.to_string());
        Ok(input)
    })?;
    recheck(store, &roots, &images)?;
    Ok(Some(json!({
        "revision":revision,"collectionRoots":ids,"galleryIds":ids,
        "title":roots[0]["title"],"description":roots[0]["description"].as_str().unwrap_or(""),"assets":assets
    })))
}

/// Stage reviewed galleries for an initial sale or subscription. The caller
/// expands volumes and persists each reservation before the private put.
pub fn prepare_reviewed<C: Catalogue>(
    store: &mut C,
    scope: &V,
    reviewed: &[V],
    mut save: impl FnMut(&mut C, management::assets::Upload) -> Result<V>,
) -> Result<V> {
    if store.tenant() != scope["deploymentId"]
        || store.owner() != scope["ownerId"]
        || !matches!(scope["environment"].as_str(), Some("sandbox" | "live"))
        || [store.tenant(), store.owner()]
            .iter()
            .any(|s| s.is_empty() || s.contains(['/', '\\']) || matches!(*s, "." | ".."))
    {
        return Err(Error::ForeignScope);
    }
    if reviewed.is_empty() || !store.creator_allowed()? {
        return Err(Error::CollectionUnavailable);
    }
    let all = store.collections()?;
    let mut seen = HashSet::new();
    let roots = reviewed
        .iter()
        .map(|item| {
            let id = string(&item["collectionId"])?;
            if !seen.insert(id) {
                return Err(Error::StaleCollection);
            }
            all.iter()
                .find(|r| r["collectionId"] == id && r["creatorId"] == store.owner())
                .ok_or(Error::CollectionUnavailable)
        })
        .collect::<Result<Vec<_>>>()?;
    let images = capture(store, &roots, Some(reviewed))?;
    if images.is_empty() {
        return Ok(V::Null);
    }
    let revision = content_revision(&roots, &images);
    let files = stage(store, &images, |store, input, object, bytes| {
        let upload = management::assets::Upload::collection(scope.clone(), input, object, bytes)?;
        let row = save(store, upload)?;
        if !same(scope, &row) || row["publicPreview"] != false || row["state"] != "available" {
            return Err(Error::InvalidAsset);
        }
        Ok(json!(string(&row["id"])?))
    })?;
    recheck(store, &roots, &images)?;
    if !store.creator_allowed()? {
        return Err(Error::CollectionUnavailable);
    }
    let current = capture(store, &roots, Some(reviewed))?;
    if content_revision(&roots, &current) != revision {
        return Err(Error::StaleWork);
    }
    Ok(json!({"revision":revision,"files":files}))
}
