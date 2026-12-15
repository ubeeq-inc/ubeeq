//! Initial retained inventory for the active Creator creation transaction.
//!
//! This module only prepares conditional inserts. An existing Creator cannot
//! obtain a fresh inventory from the receipt recovery path.
use super::{NewCreator, records::checksum};
use serde_json::{Value, json};
use std::collections::HashSet;

mod codec;

/// Trusted creation defaults. Object insertion order contributes to checksums.
pub struct Seed<'a> {
    pub kind: &'a str,
    pub key: &'a str,
    pub value: Value,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SeedError {
    InvalidScope,
    InvalidEntity,
    DuplicateAddress,
    PhysicalLimit,
}

/// All records must be inserted if absent in the same guarded transaction.
/// This value is a write plan only. It is never evidence of an actual birth.
pub struct RetainedPlan {
    pub creator: Value,
    pub host_records: Vec<Value>,
}

impl NewCreator<'_> {
    /// Prepare the retained-v1 writer. The trusted adapter sizes each complete
    /// physical record, including metadata and index keys it will add. It must
    /// also check the final transaction limits before committing. The callback
    /// is only a sizing function. It must never issue writes.
    pub fn retained(
        self,
        tenant: &str,
        initial: &[Seed<'_>],
        fits: impl Fn(&Value) -> bool,
    ) -> Result<RetainedPlan, SeedError> {
        let mut creator = self.record().clone();
        let scope = json!({
            "instanceId":creator["instanceId"],"tenantId":tenant,"creatorId":creator["id"],
            "cellId":creator["homeCellId"],"region":creator["dataHomeRegion"]
        });
        if scope.as_object().unwrap().values().any(|v| {
            v.as_str()
                .is_none_or(|s| s.is_empty() || s.encode_utf16().count() > 200)
        }) {
            return Err(SeedError::InvalidScope);
        }
        creator["contentAuthority"] = json!("retained-v1");
        let envelope = |id: &str, key: &str, value: Value| {
            json!({
                "id":id, "instanceId":scope["instanceId"], "homeCellId":scope["cellId"],
                "dataHomeRegion":scope["region"],"dataHomeAssignedAt":creator["dataHomeAssignedAt"],
                "routingRevision":creator["routingRevision"],"namespace":"retained-creator-content",
                "scopeId":scope["creatorId"],"key":key,"value":value
            })
        };
        let mut keys = HashSet::new();
        let mut rows = Vec::new();
        for seed in initial {
            if seed.kind.is_empty()
                || seed.key.is_empty()
                || !seed.value.is_object()
                || ["tenantId", "creatorId"]
                    .iter()
                    .any(|k| seed.value.get(*k).is_some_and(|v| v != &scope[*k]))
            {
                return Err(SeedError::InvalidEntity);
            }
            if !keys.insert((seed.kind, seed.key)) {
                return Err(SeedError::DuplicateAddress);
            }
            codec::encode(&scope, seed, &envelope, &fits, &mut rows)?;
        }
        let mut ids = rows
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        // Physical IDs use only ASCII, so byte order matches UTF-16 ordering.
        ids.sort_unstable();
        let inventory =
            json!({"count":ids.len(),"hash":checksum(&serde_json::to_vec(&ids).unwrap())});
        let cohort = envelope(
            &codec::id(&scope, &json!("cohort")),
            "cohort",
            json!({
                "schemaVersion":1,"tenantId":tenant,"creatorId":scope["creatorId"],"inventory":inventory
            }),
        );
        if !fits(&cohort) {
            return Err(SeedError::PhysicalLimit);
        }
        rows.push(cohort);
        Ok(RetainedPlan {
            creator,
            host_records: rows,
        })
    }
}

#[cfg(test)]
mod tests;
