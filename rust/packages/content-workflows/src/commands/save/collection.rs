//! Final collection mutation under the originating Creator's organization.
//! No provider mapping, publication history or pending job is discarded.
use super::*;

/// Only needed for a new collection workflow. Absence of an existing
/// profile must be confirmed in the authorized Creator's current inventory.
pub struct Organization<'a> {
    pub state: &'a Value,
    pub collection: Option<&'a Value>,
    /// Current and historical slugs held by other collections.
    pub occupied: &'a BTreeSet<String>,
}

fn changed() -> Error {
    conflict("The Collection changed outside this preparation. Review its current contents.")
}

fn slug(title: &str, id: &str) -> String {
    // The stored collection contract lowercases before replacing runs
    // outside ASCII. Unlike Work aliases it does no Unicode decomposition.
    let mut slug = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(140);
    if slug.is_empty() {
        slug.push_str("collection")
    }
    format!("{slug}-{}", &id[..8])
}

impl Accepted {
    /// Resolve the existing profile, effective membership, organization
    /// state and aliases only when this returns an ID.
    pub fn collection_id(&self) -> Option<String> {
        let row = self.snapshot();
        (row["entry"]["target"].is_null() && row["arrangement"] == "collection")
            .then(|| fingerprint(&json!([row["id"], "collection"]))[..40].to_owned())
    }
}

impl Assembled<'_> {
    fn cover(&self, refs: &References) -> Result<Option<Value>> {
        if self.parent.snapshot()["settings"]["structure"]["cover"] != "first_eligible_image" {
            return Ok(None);
        }
        for work in &self.work_ids {
            let row = &refs
                .units
                .get(&Unit::Work(work.clone()))
                .and_then(Option::as_ref)
                .ok_or_else(damaged)?
                .profile;
            if matches!(row["kind"].as_str(), Some("image" | "gallery"))
                && let Some(id) = row["primaryAssetId"].as_str().filter(|s| !s.is_empty())
            {
                return Ok(Some(json!(id)));
            }
        }
        Ok(None)
    }
    pub(super) fn organize(
        &self,
        scope: Scope<'_>,
        id: &str,
        refs: &References,
        input: Organization<'_>,
        now: &str,
    ) -> Result<Value> {
        let mut state = input.state.clone();
        if state.get("creatorId").is_some_and(|s| s != scope.creator)
            || state.get("tenantId").is_some_and(|s| s != scope.tenant)
        {
            return Err(damaged());
        }
        let revision = state["revision"]
            .as_u64()
            .filter(|n| *n < MAX_REVISION)
            .ok_or_else(damaged)?;
        state["revision"] = json!(revision + 1);
        let row = self.parent.snapshot();
        let title = row["title"].as_str().ok_or_else(damaged)?;
        let existing = self.current["units"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .find(|u| u["id"] == id);
        let (mut collection, prior) = match input.collection {
            Some(profile) => {
                if profile["status"] != "draft" {
                    return Err(changed());
                }
                let prior =
                    references::profile_revision(profile, scope, &Unit::Collection(id.into()))
                        .map_err(|_| changed())?;
                if prior >= MAX_REVISION
                    || existing.is_some_and(|u| u["kind"] != "collection" || u["revision"] != prior)
                {
                    return Err(changed());
                }
                (profile.clone(), prior)
            }
            None if existing.is_some() => return Err(changed()),
            None => {
                let alias = slug(title, id);
                if input.occupied.contains(&alias) {
                    return Err(changed());
                }
                (
                    json!({"collectionId":id,"tenantId":scope.tenant,"creatorId":scope.creator,"slug":alias,"slugHistory":[alias],
                    "status":"draft","visibility":"private","createdAt":now}),
                    0,
                )
            }
        };
        collection["title"] = json!(title);
        collection["type"] = row["collectionType"].clone();
        if !collection["type"].is_string() {
            return Err(damaged());
        }
        collection["updatedAt"] = json!(now);
        collection["category"] = json!(if row["settings"]["access"] == "premium" {
            "premium"
        } else {
            "free_preview"
        });
        collection["revision"] = json!(prior + 1);
        if let Some(cover) = self.cover(refs)? {
            collection["coverAssetId"] = cover
        } else {
            collection
                .as_object_mut()
                .ok_or_else(damaged)?
                .remove("coverAssetId");
        }
        let mut seen = BTreeSet::new();
        let members:Vec<Value>=self.work_ids.iter().filter(|work|seen.insert(*work)).enumerate().map(|(position,work)|
            json!({"collectionId":id,"workId":work,"position":position,"addedAt":now})).collect();
        Ok(
            json!({"tenantId":scope.tenant,"creatorId":scope.creator,"expectedRevision":revision,"state":state,"collection":collection,
            "expectedCollectionRevision":prior,"members":members}),
        )
    }
}
