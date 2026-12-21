use crate::LocalTime;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use ubeeq_ecmascript_date::parse;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Release {
    Draft,
    Scheduled,
    Published,
    Unpublished,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Released,
    Selected,
}

/// The persisted destination record. Extension fields are carried through
/// planning. Hosts must project a public response separately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publication {
    pub collection_id: String,
    pub destination: String,
    pub revision: u64,
    pub release: Release,
    pub audience: String,
    pub scope: Scope,
    pub selected_work_ids: Vec<String>,
    pub released_work_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default)]
    pub excluded: Vec<Exclusion>,
    #[serde(default)]
    pub included_work_ids: Vec<String>,
    #[serde(flatten)]
    pub extensions: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Eligibility {
    pub work_id: String,
    pub allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exclusion {
    pub work_id: String,
    pub reason: String,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct InvalidPublication;
impl std::fmt::Display for InvalidPublication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Choose valid release, scope, schedule and collection members.")
    }
}
impl std::error::Error for InvalidPublication {}

/// A scheduled release is visible at the scheduled instant. Invalid
/// dates, including an invalid evaluation clock, never release a page.
pub fn is_released(
    release: Release,
    scheduled_at: Option<&str>,
    now: &str,
    zone: &impl LocalTime,
) -> bool {
    let Some(clock) = parse(now, zone) else {
        return false;
    };
    match release {
        Release::Published => true,
        Release::Scheduled => scheduled_at
            .and_then(|s| parse(s, zone))
            .is_some_and(|at| at <= clock),
        _ => false,
    }
}

fn unique_subset(ids: &[String], members: &HashSet<&str>) -> bool {
    let mut seen = HashSet::new();
    ids.iter()
        .all(|id| members.contains(id.as_str()) && seen.insert(id))
}

impl Publication {
    pub fn released(&self, now: &str, zone: &impl LocalTime) -> bool {
        is_released(self.release, self.scheduled_at.as_deref(), now, zone)
    }

    /// Validate a proposed release. A newly added member requires an
    /// explicit release even when the scope includes the entire collection.
    pub fn plan(
        mut self,
        members: &[String],
        eligibility: &[Eligibility],
        now: &str,
        zone: &impl LocalTime,
    ) -> Result<Self, InvalidPublication> {
        let clock = parse(now, zone).ok_or(InvalidPublication)?;
        let current: HashSet<_> = members.iter().map(String::as_str).collect();
        if self.collection_id.is_empty()
            || self.destination.is_empty()
            || self.audience.is_empty()
            || !(1..=9_007_199_254_740_991).contains(&self.revision)
            || current.len() != members.len()
            || !unique_subset(&self.released_work_ids, &current)
            || !unique_subset(&self.selected_work_ids, &current)
            || self.release == Release::Scheduled
                && self
                    .scheduled_at
                    .as_deref()
                    .and_then(|s| parse(s, zone))
                    .is_none_or(|at| at <= clock)
        {
            return Err(InvalidPublication);
        }
        let selected: HashSet<_> = self.selected_work_ids.iter().collect();
        let released: HashSet<_> = self.released_work_ids.iter().collect();
        let decisions: HashMap<_, _> = eligibility.iter().map(|v| (&v.work_id, v)).collect();
        self.included_work_ids.clear();
        self.excluded.clear();
        for id in members {
            if self.scope == Scope::Selected && !selected.contains(id) {
                continue;
            }
            let reason = if !released.contains(id) {
                "Not released for this destination."
            } else {
                let decision = decisions.get(id);
                if decision.is_some_and(|v| v.allowed) {
                    self.included_work_ids.push(id.clone());
                    continue;
                }
                decision
                    .and_then(|v| v.reason.as_deref())
                    .unwrap_or("Destination eligibility has not been established.")
            };
            self.excluded.push(Exclusion {
                work_id: id.clone(),
                reason: reason.to_owned(),
            });
        }
        self.updated_at = now.to_owned();
        if self.release == Release::Published && self.published_at.is_none() {
            self.published_at = Some(now.to_owned());
        }
        Ok(self)
    }

    /// Evaluate a saved release for a read. Removed members do not invalidate
    /// unrelated Works. A due schedule is evaluated as published, without
    /// replacing its stored phase. Do not persist this derived view.
    pub fn evaluate(
        mut self,
        members: &[String],
        eligibility: &[Eligibility],
        now: &str,
        zone: &impl LocalTime,
    ) -> Result<Self, InvalidPublication> {
        let current: HashSet<_> = members.iter().collect();
        self.selected_work_ids.retain(|id| current.contains(id));
        self.released_work_ids.retain(|id| current.contains(id));
        let release = self.release;
        if self.released(now, zone) {
            self.release = Release::Published;
        }
        let mut result = self.plan(members, eligibility, now, zone)?;
        result.release = release;
        Ok(result)
    }
}
