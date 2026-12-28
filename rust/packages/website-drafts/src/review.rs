//! Prepare the private record consumed by the website publisher. The host
//! supplies authorized, revisioned records and verified asset metadata. No
//! remote call, acceptance, generation change or deployment occurs here.
use super::{MAX, Scope};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use ubeeq_runtime_contracts::identity::fingerprint;
mod limits;
#[cfg(test)]
mod tests;

/// Stable error codes shared with the editor. No private records are returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReviewError(pub &'static str);

type Result<T> = std::result::Result<T, ReviewError>;
const INVALID: ReviewError = ReviewError("invalid_snapshot");
const FOREIGN: ReviewError = ReviewError("foreign_reference");

/// A target and its currently authorized connection, if required. Neither
/// the target's private configuration nor the credentials enter a plan.
pub struct Destination<'a> {
    pub target: &'a Value,
    pub connection: Option<&'a Value>,
}

/// Trusted inputs to one review. Allocate an opaque, unique plan ID and take
/// a clock sample in the host. The policy revision must cover every dependency
/// from [dependencies] and all chosen destinations.
pub struct Review<'a> {
    pub scope: Scope<'a>,
    pub actor_id: &'a str,
    pub plan_id: &'a str,
    pub now: OffsetDateTime,
    pub policy_revision: &'a str,
    pub limits: &'a Value,
    pub binding: Option<&'a Value>,
}

fn key(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(INVALID)
}
fn version(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .filter(|v| *v > 0 && *v <= MAX)
        .ok_or(INVALID)
}
fn rows<'a>(value: &'a Value, name: &str) -> Result<&'a [Value]> {
    value[name].as_array().map(Vec::as_slice).ok_or(INVALID)
}
fn time_string(value: OffsetDateTime) -> Result<String> {
    let err = ReviewError("invalid_time");
    let value = value.to_offset(time::UtcOffset::UTC);
    let iso = value.format(&Rfc3339).map_err(|_| err)?;
    Ok(format!(
        "{}.{:03}Z",
        iso.get(..19).ok_or(err)?,
        value.millisecond()
    ))
}

/// Capture revisions in wire order. Equal dependencies are intentionally
/// retained. Reordering or deduplicating the input changes the approval.
pub fn dependencies(snapshot: &Value) -> Result<Vec<Value>> {
    let website = &snapshot["website"];
    let workspace = key(&website["workspaceId"])?;
    let mut out = vec![
        json!({"kind":"website","id":key(&website["id"])?,"revision":version(&website["revision"])?.to_string()}),
    ];
    for dep in rows(snapshot, "dependencies")? {
        if !matches!(
            dep["kind"].as_str(),
            Some("website" | "document" | "publication" | "asset" | "catalogue" | "policy")
        ) {
            return Err(INVALID);
        }
        key(&dep["id"])?;
        key(&dep["revision"])?;
        out.push(dep.clone());
    }
    for (field, kind, identity) in [
        ("documents", "document", "id"),
        ("galleries", "publication", "publicationId"),
        ("assets", "asset", "id"),
    ] {
        for row in rows(snapshot, field)? {
            if row["workspaceId"] != workspace {
                return Err(FOREIGN);
            }
            let revision = version(&row["revision"])?.to_string();
            let revision = if field == "assets" {
                format!("{revision}:{}", key(&row["checksum"])?)
            } else {
                revision
            };
            out.push(json!({"kind":kind,"id":key(&row[identity])?,"revision":revision}));
        }
    }
    Ok(out)
}

impl Destination<'_> {
    fn resolve(&self, scope: Scope<'_>) -> Result<Value> {
        let t = self.target;
        if t["workspaceId"] != scope.workspace_id || t["websiteId"] != scope.website_id {
            return Err(FOREIGN);
        }
        let mut out = json!({"id":key(&t["id"])?,"accountId":key(&t["accountId"])?,"revision":version(&t["revision"])?});
        match (t.get("connectionId"), self.connection) {
            (None, None) => {}
            (Some(id), Some(c))
                if c["id"] == key(id)?
                    && c["state"] == "connected"
                    && c["workspaceId"] == scope.workspace_id
                    && c["accountId"] == t["accountId"]
                    && key(&c["family"])? == key(&t["family"])? =>
            {
                out["connectionRevision"] = json!(version(&c["revision"])?);
            }
            _ => return Err(ReviewError("reconnect_required")),
        }
        Ok(out)
    }
}

impl Review<'_> {
    /// Form a 15-minute, unaccepted plan for a private snapshot. Supply
    /// snapshot metadata without inline bytes. `sizes` maps bundled asset IDs
    /// to verified byte lengths. The host binds the private bytes by checksum
    /// and atomically stores the snapshot under the returned reference.
    pub fn plan(
        &self,
        current: &Value,
        snapshot: &Value,
        sizes: &BTreeMap<String, u64>,
        destinations: &[Destination<'_>],
    ) -> Result<Value> {
        let scope = self.scope;
        if self.plan_id.trim().is_empty()
            || scope.workspace_id.trim().is_empty()
            || scope.website_id.trim().is_empty()
            || self.actor_id.trim().is_empty()
            || self.policy_revision.trim().is_empty()
            || current["workspaceId"] != scope.workspace_id
            || current["id"] != scope.website_id
            || current.get("deletedAt").is_some()
        {
            return Err(FOREIGN);
        }
        if version(&current["revision"])? != scope.expected_revision {
            return Err(ReviewError("revision_conflict"));
        }
        if snapshot["website"] != *current
            && fingerprint(&snapshot["website"]) != fingerprint(current)
        {
            return Err(ReviewError("snapshot_changed"));
        }
        let invalid_targets = ReviewError("invalid_targets");
        if !(1..=20).contains(&destinations.len()) {
            return Err(invalid_targets);
        }
        let mut seen = BTreeSet::new();
        let mut targets = Vec::new();
        for destination in destinations {
            if !seen.insert(key(&destination.target["id"])?) {
                return Err(invalid_targets);
            }
            targets.push(destination.resolve(scope)?);
        }
        limits::check(snapshot, self.limits, sizes)?;
        let dependencies = dependencies(snapshot)?;
        let mut approval =
            json!({"snapshot":snapshot,"policyRevision":self.policy_revision,"targets":targets});
        let mut plan = json!({
            "id":self.plan_id, "workspaceId":scope.workspace_id, "actorId":self.actor_id, "websiteId":scope.website_id,
            "websiteRevision":scope.expected_revision,"creatorIdentityId":key(&current["creatorIdentityId"])?,
            "snapshotReference":format!("publish-snapshot-{}",self.plan_id),
            "dependencies":dependencies, "targets":targets, "policyRevision":self.policy_revision, "limits":self.limits,
            "createdAt":time_string(self.now)?,
            "expiresAt":time_string(self.now.checked_add(Duration::minutes(15)).ok_or(ReviewError("invalid_time"))?)?,
        });
        if let Some(binding) = self.binding {
            let selected =
                json!({"id":key(&binding["id"])?,"revision":version(&binding["revision"])?});
            if binding != &selected {
                return Err(ReviewError("invalid_binding"));
            }
            plan["binding"] = selected.clone();
            approval["binding"] = selected;
        }
        plan["fingerprint"] = json!(fingerprint(&approval));
        Ok(plan)
    }
}
