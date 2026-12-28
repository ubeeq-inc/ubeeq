//! Resume one bounded part of a reviewed publication. All inputs come from
//! an authorized host snapshot, never from the request asking to run a job.
use super::*;

const STALE: PlanError = PlanError {
    code: "GENERATION_CONFLICT",
    message: "The reviewed publication dispatch changed. Reload the active release.",
};

/// The exact saved target. Only a single Work can advance a native step.
/// For a website the entire publication set belongs to one approved plan.
#[derive(Debug, PartialEq)]
pub enum Source {
    Native {
        visibility: String,
        requirement: Value,
    },
    Website {
        review: Value,
        requirements: Vec<Value>,
    },
}

#[derive(Debug, PartialEq)]
pub struct Step {
    pub actor_id: String,
    pub operation_key: String,
    pub source: Source,
    /// Commit alongside the publication or a durable, idempotent handoff
    /// under the original dispatch revision and the current lease fence.
    pub next: Value,
    tenant: String,
    creator: String,
}

fn revision(v: &Value) -> Result<String> {
    crate::capture::revision(&v["revision"]).map_err(|_| CHANGED)
}

impl Step {
    pub fn requirements(&self) -> &[Value] {
        match &self.source {
            Source::Native { requirement, .. } => std::slice::from_ref(requirement),
            Source::Website { requirements, .. } => requirements,
        }
    }

    /// Check the complete current source set for this step. The host still
    /// verifies edit rights, holds, media policy and active membership.
    pub fn verify_works(&self, works: &[&Value]) -> Result<()> {
        let mut wanted = HashMap::new();
        for row in self.requirements() {
            let id = key(row, "workId")?;
            let expected = key(row, "contentRevision")?;
            if wanted
                .insert(id, expected)
                .is_some_and(|other| other != expected)
            {
                return Err(CHANGED);
            }
        }
        for work in works {
            if work["tenantId"] != self.tenant
                || work["creatorId"] != self.creator
                || !work["deletedAt"].is_null()
                || matches!(work["status"].as_str(), Some("archived" | "deleted"))
                || wanted.remove(key(work, "workId")?) != Some(revision(work)?.as_str())
            {
                return Err(SOURCE);
            }
            if matches!(self.source, Source::Native { .. })
                && !work["fieldMetadata"].is_null()
                && work["fieldMetadata"] != false
            {
                return Err(CHANGED);
            }
        }
        if wanted.is_empty() {
            Ok(())
        } else {
            Err(SOURCE)
        }
    }

    /// Compare an independently loaded, authorized plan and its hosting
    /// targets. The host must also verify the plan's expiry and authority.
    pub fn verify_site(&self, plan: &Value, targets: &[&Value]) -> Result<()> {
        let Source::Website {
            review,
            requirements,
        } = &self.source
        else {
            return Err(SITE);
        };
        for name in [
            "ownerId",
            "websiteId",
            "planId",
            "fingerprint",
            "publicationIds",
        ] {
            if plan[name] != review[name] {
                return Err(SITE);
            }
        }
        let mut current = HashMap::new();
        for target in targets {
            let id = key(target, "id")?;
            if target.get("tenantId").is_some_and(|v| *v != self.tenant)
                || target["websiteId"] != review["websiteId"]
                || target["workspaceId"] != review["ownerId"]
                || target["serving"] == "suspended"
                || current.insert(id, *target).is_some()
            {
                return Err(SITE);
            }
        }
        for row in requirements {
            let binding = &row["target"];
            let id = key(binding, "targetId")?;
            let target = current.get(id).ok_or(SITE)?;
            let connection = optional(target, "connectionId")?.unwrap_or(id);
            if binding["provider"] != "website"
                || binding["accountId"] != target["accountId"]
                || binding["connectionId"] != connection
                || binding["postType"] != format!("gallery:{}", key(row, "placementId")?)
            {
                return Err(SITE);
            }
        }
        Ok(())
    }
}

fn advance(dispatch: &Value, count: usize, cursor: usize, more: Option<usize>) -> Value {
    let mut next = dispatch.clone();
    if let Some(index) = more {
        next["workCursor"] = json!(index);
    } else {
        if let Some(map) = next.as_object_mut() {
            map.remove("workCursor");
        }
        next["cursor"] = json!(cursor + 1);
        if cursor + 1 == count {
            next["state"] = json!("complete");
        }
    }
    next
}

impl Scope<'_> {
    /// Decode an activated manifest and select the next independently
    /// committable source operation. This never advances stored state.
    /// The release, dispatch and chunks must be loaded in the caller's
    /// tenant, Creator and cell with a current claim and actor grant.
    pub fn next_source(
        &self,
        release: &Value,
        dispatch: &Value,
        operations: &Value,
        mut manifest: Value,
    ) -> Result<Step> {
        let collection = key(self.collection, "collectionId")?;
        let id = key(release, "releaseId")?;
        let actor = key(release, "actorId")?;
        if release["schemaVersion"] != 1
            || release["tenantId"] != self.tenant
            || release["creatorId"] != self.creator
            || release["collectionId"] != collection
            || release.get("contentReleaseActivation").is_some()
            || !matches!(release["claimState"].as_str(), Some("reserved" | "noop"))
            || !matches!(release["state"].as_str(), Some("waiting" | "ready"))
            || dispatch["releaseId"] != id
            || dispatch["state"] != "pending"
            || dispatch["operations"]["checksum"] != fingerprint(operations)
            || release["manifest"] != manifest["reference"]
        {
            return Err(STALE);
        }
        if self.collection["tenantId"] != self.tenant
            || self.collection["creatorId"] != self.creator
            || self.collection["status"] == "deleted"
            || !self.collection["deletedAt"].is_null()
            || self.collection["managementState"] == "archived"
            || release["collectionRevision"] != revision(self.collection)?
        {
            return Err(CHANGED);
        }
        let Value::Array(chunks) = manifest.get_mut("chunks").ok_or(STALE)?.take() else {
            return Err(STALE);
        };
        let rows = manifest::read(release, &release["manifest"], chunks)?;
        let normalized = check(operations, &rows, Phase::Saved)?;
        let cursor = dispatch["cursor"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(STALE)?;
        let op = normalized.get(cursor).ok_or(STALE)?;
        if operations.as_array() != Some(&normalized) {
            return Err(STALE);
        }
        let key_prefix = format!("collection-release:{id}:{cursor}");
        let (source, operation_key, more) = match op["kind"].as_str() {
            Some("native") => {
                let work_index = match dispatch.get("workCursor") {
                    None => 0,
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|&v| v > 0)
                        .ok_or(STALE)?,
                };
                let works = list(op, "workIds")?;
                let work = works.get(work_index).ok_or(STALE)?;
                let mut matches = rows
                    .into_iter()
                    .filter(|r| r["kind"] == "native" && r["workId"] == *work);
                let requirement = matches.next().ok_or(NATIVE)?;
                let target = &requirement["target"];
                let visibility = key(op, "visibility")?;
                if matches.next().is_some()
                    || requirement["required"] != true
                    || requirement["placementId"] != collection
                    || key(&requirement, "publicationId")?.starts_with("ambiguous:")
                    || target["provider"] != self.native_provider
                    || target["accountId"] != self.creator
                    || target["connectionId"] != format!("native:{}", self.creator)
                    || target["targetId"] != collection
                    || target["postType"] != "collection"
                {
                    return Err(NATIVE);
                }
                let source = Source::Native {
                    visibility: visibility.into(),
                    requirement,
                };
                (
                    source,
                    format!("{key_prefix}:{work_index}"),
                    (work_index + 1 < works.len()).then_some(work_index + 1),
                )
            }
            Some("website") => {
                if dispatch.get("workCursor").is_some() {
                    return Err(STALE);
                }
                let review = &op["review"];
                let ids = strings(list(review, "publicationIds")?)?;
                let requirements: Vec<_> = rows
                    .into_iter()
                    .filter(|r| {
                        r["kind"] == "website"
                            && r["required"] == true
                            && r["publicationId"]
                                .as_str()
                                .is_some_and(|id| ids.contains(id))
                    })
                    .collect();
                if requirements.len() != ids.len() {
                    return Err(SITE);
                }
                (
                    Source::Website {
                        review: review.clone(),
                        requirements,
                    },
                    key_prefix,
                    None,
                )
            }
            _ => return Err(STALE),
        };
        Ok(Step {
            actor_id: actor.into(),
            tenant: self.tenant.into(),
            creator: self.creator.into(),
            source,
            operation_key,
            next: advance(dispatch, normalized.len(), cursor, more),
        })
    }
}
