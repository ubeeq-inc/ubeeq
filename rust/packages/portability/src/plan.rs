use super::*;
use Resource::*;

/// An inventory must cover every owner in the target namespace. Provide
/// an empty set after a successful lookup that returned no collisions.
/// A missing namespace can never stand in for a failed lookup.
pub struct Target<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub existing: BTreeMap<Resource, BTreeSet<&'a str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slug<'a> {
    pub resource: Resource,
    pub id: &'a str,
    pub slug: &'a str,
}
impl Parsed {
    /// Ordered, read-only collision report compatible with content-v1.
    pub fn plan(&self, target: &Target<'_>) -> Result<Value> {
        if !valid_id(target.tenant) || !valid_id(target.creator) {
            return Err(Error::InvalidTarget);
        }
        let mut conflicts = Vec::new();
        for kind in Resource::ALL {
            let ids = self.ids(kind);
            let Some(used) = target.existing.get(&kind) else {
                if matches!(kind, Work | Asset | Collection) || !ids.is_empty() {
                    return Err(Error::MissingInventory);
                }
                continue;
            };
            if used.len() > 100_000 || used.iter().any(|s| !valid_id(s)) {
                return Err(Error::InvalidTarget);
            }
            for key in ids {
                if used.contains(key.as_str()) {
                    conflicts.push(json!({"resource":kind.name(),"id":key,"reason":"id_exists"}))
                }
            }
        }
        Ok(
            json!({"source":{"tenantId":self.tenant(),"creatorId":self.creator()},
            "target":{"tenantId":target.tenant,"creatorId":target.creator},
            "counts":self.counts(),"conflicts":conflicts,"assetsRequiringVerification":self.ids(Asset),
            "executionAuthorized":false,"remainingChecks":["target_authorization","product_fields_and_policy","slug_and_related_record_conflicts","object_access_and_integrity","live_state_exclusion","transactional_commit"]}),
        )
    }

    /// Capture every candidate before querying the host. Deleted rows carry
    /// no active alias. Repeated aliases on a single row count once.
    pub fn slugs(&self, max: usize) -> Result<Vec<Slug<'_>>> {
        if max == 0 || max as u128 > 9_007_199_254_740_991 {
            return Err(Error::SlugLimit);
        }
        let mut result = Vec::new();
        for (kind, entries) in [(Work, "works"), (Collection, "collections")] {
            for (entry, key) in array(&self.manifest, entries)?.iter().zip(self.ids(kind)) {
                let row = &entry[kind.name()];
                if row["status"] == "deleted" {
                    continue;
                }
                let history = optional(row, "slugHistory").map_err(|_| Error::InvalidSlugs)?;
                let mut seen = BTreeSet::new();
                for name in row.get("slug").into_iter().chain(history) {
                    let slug = id(name).map_err(|_| Error::InvalidSlugs)?;
                    if !seen.insert(slug) {
                        continue;
                    }
                    if result.len() >= max {
                        return Err(Error::SlugLimit);
                    }
                    result.push(Slug {
                        resource: kind,
                        id: key,
                        slug,
                    })
                }
            }
        }
        Ok(result)
    }
    /// Lookups must be complete and scoped to the target tenant and Creator.
    pub fn slug_conflicts(
        &self,
        max: usize,
        existing: &BTreeSet<(Resource, &str)>,
    ) -> Result<Vec<Value>> {
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        for item in self.slugs(max)? {
            let key = (item.resource, item.slug);
            let conflict = |reason: &str| json!({"resource":item.resource.name(),"id":item.id,"slug":item.slug,"reason":reason});
            if !seen.insert(key) {
                result.push(conflict("duplicate_import_slug"))
            }
            if existing.contains(&key) {
                result.push(conflict("slug_exists"))
            }
        }
        Ok(result)
    }
    /// Bind preflight to the accepted content, exact target and explicit
    /// remappings. The fingerprint neither authorizes nor executes a restore.
    pub fn restore_fingerprint(&self, target: &Value, bindings: &Value) -> Result<String> {
        for key in ["tenantId", "creatorId", "restoreId"] {
            if target[key].as_str().is_none_or(|s| {
                s.is_empty()
                    || s.len() > 200
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
            }) {
                return Err(Error::InvalidTarget);
            }
        }
        canonical::fingerprint(&self.manifest, target, bindings)
    }
}
