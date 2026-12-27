//! Reconcile saved Discord posts against a caller-authorized catalogue.
//! No I/O or provider tokens. Supply one current cell and read generation.
//! Keep the canonical representation private to the fingerprint callback.
use super::{Error, Result, stable_json};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// An entry must be supplied for each requested Work. An explicitly absent
/// record differs from failing to read it. Some stores return JSON null
/// instead of omitting a missing Work, which affects the historical digest.
pub struct Source<'a> {
    pub work: Option<&'a Value>,
    pub assets: &'a [Value],
}
/// The original order uses the member positions, never a locale sort on IDs.
pub struct Collection<'a> {
    pub record: &'a Value,
    pub members: &'a [Value],
}
/// Tenant and Creator come from the authenticated host, never the request body.
/// Validate physical keys, permissions and the current cell before building it.
pub struct Catalogue<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub works: BTreeMap<String, Source<'a>>,
}

fn id<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or(Error::InvalidSnapshot)
}
fn present(row: &Value, key: &str) -> bool {
    match &row[key] {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn entries<'a>(row: &'a Value, key: &str) -> Result<&'a [Value]> {
    row[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error::InvalidSnapshot)
}

impl Catalogue<'_> {
    fn scope(&self, row: &Value, creator_key: &str) -> Result<()> {
        if id(row, "tenantId")? != self.tenant || id(row, creator_key)? != self.creator {
            return Err(Error::InvalidSnapshot);
        }
        Ok(())
    }
    fn source(&self, work_id: &str) -> Result<&Source<'_>> {
        let record = self.works.get(work_id).ok_or(Error::InvalidSnapshot)?;
        if let Some(work) = record.work.filter(|work| !work.is_null()) {
            self.scope(work, "creatorId")?;
            if id(work, "workId")? != work_id {
                return Err(Error::InvalidSnapshot);
            }
        }
        let mut seen = BTreeSet::new();
        for asset in record.assets {
            self.scope(asset, "creatorId")?;
            if !seen.insert(id(asset, "assetId")?)
                || asset.get("workId").is_some_and(|w| w != work_id)
            {
                return Err(Error::InvalidSnapshot);
            }
        }
        Ok(record)
    }

    /// Compare the original image identities and bytes. A text-only edit
    /// does not change an image. Covers have their own review process.
    pub fn images_changed(&self, delivery: &Value) -> Result<bool> {
        self.scope(delivery, "creatorIdentityId")?;
        if delivery["status"] != "sent" || delivery["discordPublication"].is_null() {
            return Ok(false);
        }
        let mut changed = false;
        let mut cache = BTreeMap::new();
        for batch in entries(&delivery["discordPublication"], "batches")? {
            for file in entries(batch, "files")? {
                if present(file, "collectionCover") || !id(file, "mime")?.starts_with("image/") {
                    continue;
                }
                let work = id(file, "workId")?;
                let asset = id(file, "assetId")?;
                if !cache.contains_key(work) {
                    let index = self
                        .source(work)?
                        .assets
                        .iter()
                        .map(|a| Ok((id(a, "assetId")?, a)))
                        .collect::<Result<BTreeMap<_, _>>>()?;
                    cache.insert(work, index);
                }
                changed |= cache[work].get(asset).is_none_or(|current| {
                    present(current, "deletedAt")
                        || present(current, "replacedByAssetId")
                        || current.get("checksumSha256") != file.get("checksum")
                });
            }
        }
        Ok(changed)
    }

    /// Use the current collection if it still exists. Otherwise resolve the
    /// saved Works, including repeated references. The callback must return
    /// the same digest format as the original editor. This is not authority
    /// to edit a post or proof of a remote effect.
    pub fn source_signature<T>(
        &self,
        delivery: &Value,
        collection: Option<Collection<'_>>,
        fingerprint: impl FnOnce(&[u8]) -> T,
    ) -> Result<T> {
        self.scope(delivery, "creatorIdentityId")?;
        let publication = &delivery["discordPublication"];
        let mut value = json!({});
        let ids = if let Some(collection) = collection {
            self.scope(collection.record, "creatorId")?;
            let key = id(publication, "sourceCollectionId")?;
            if id(collection.record, "collectionId")? != key {
                return Err(Error::InvalidSnapshot);
            }
            value["collection"] = collection.record.clone();
            let mut members = Vec::with_capacity(collection.members.len());
            for member in collection.members {
                if id(member, "collectionId")? != key {
                    return Err(Error::InvalidSnapshot);
                }
                members.push((
                    member["position"].as_f64().ok_or(Error::InvalidSnapshot)?,
                    id(member, "workId")?,
                ));
            }
            members.sort_by(|a, b| a.0.total_cmp(&b.0));
            members
                .into_iter()
                .map(|(_, work)| work)
                .collect::<Vec<_>>()
        } else {
            entries(publication, "works")?
                .iter()
                .map(|w| id(w, "workId"))
                .collect::<Result<Vec<_>>>()?
        };
        let mut works = Vec::with_capacity(ids.len());
        for work in ids {
            let source = self.source(work)?;
            let mut assets = Vec::new();
            for asset in source.assets {
                if !present(asset, "deletedAt") && !present(asset, "replacedByAssetId") {
                    assets.push(json!([
                        id(asset, "assetId")?,
                        asset["checksumSha256"],
                        id(asset, "status")?
                    ]));
                }
            }
            let mut item = json!({"assets":assets});
            if let Some(row) = source.work {
                item["work"] = row.clone();
            }
            works.push(item);
        }
        value["works"] = works.into();
        // The original editor wraps the snapshot once and uses unordered
        // reconciliation JSON, including for the nested asset arrays.
        Ok(fingerprint(
            stable_json(&json!({"value":value}))?.as_bytes(),
        ))
    }
}
