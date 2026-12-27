//! Pure Creator Work reads and write proposals. The caller must authorize
//! the operation in the active cell and atomically enforce the returned
//! preconditions with its own authorization, snapshot and command guards.
//! No publication, history retention or product policy is inferred here.

pub mod attachments;

use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Missing,
    Immutable,
    SlugConflict,
    RevisionConflict,
    InvalidRecord,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::Denied => "access_denied",
            Self::Missing => "not_found",
            Self::Immutable => "immutable_identity",
            Self::SlugConflict => "slug_conflict",
            Self::RevisionConflict => "revision_conflict",
            Self::InvalidRecord => "invalid_record",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Denied => "Creator content access denied.",
            Self::Missing => "Work not found",
            Self::Immutable => "Work identity and ownership cannot be changed.",
            Self::SlugConflict => "Work slug is already in use for this Creator.",
            Self::RevisionConflict => "Work changed before this revision could be committed.",
            Self::InvalidRecord => "The stored Work requires reconciliation.",
        }
    }
}

type Result<T> = std::result::Result<T, Error>;
fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|v| !v.is_empty())
        .ok_or(Error::InvalidRecord)
}

#[derive(Debug, PartialEq)]
pub struct Proposal {
    /// None requires an absent Work. A revision commit must never upsert.
    pub expected_revision: Option<u64>,
    pub work: Value,
}

pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    /// An operation-specific decision from the authenticated host.
    pub allowed: bool,
}

pub struct Inventory<'a> {
    scope: Scope<'a>,
    works: Vec<&'a Value>,
}

impl<'a> Scope<'a> {
    /// Bind a complete cell-local snapshot, including tombstones. An
    /// ambiguous identity cannot authorize either a read or a write.
    pub fn inventory(self, snapshot: impl IntoIterator<Item = &'a Value>) -> Result<Inventory<'a>> {
        if !self.allowed || self.tenant.is_empty() || self.creator.is_empty() {
            return Err(Error::Denied);
        }
        let mut ids = HashSet::new();
        let mut works = Vec::new();
        for row in snapshot {
            if row["tenantId"] != self.tenant || row["creatorId"] != self.creator {
                continue;
            }
            if !ids.insert(text(&row["workId"])?) {
                return Err(Error::InvalidRecord);
            }
            works.push(row);
        }
        Ok(Inventory { scope: self, works })
    }
}

impl<'a> Inventory<'a> {
    pub fn get(&self, id: &str) -> Result<&'a Value> {
        self.works
            .iter()
            .find(|w| w["workId"] == id)
            .copied()
            .ok_or(Error::Missing)
    }

    /// Maintain repository order. Match the complete query as a substring
    /// in one title, description or tag, including Unicode case conversion.
    pub fn list(&self, query: &str, include_deleted: bool) -> Result<Vec<&'a Value>> {
        let query = query
            .trim_matches(|ch: char| ch == '\u{feff}' || ch.is_whitespace() && ch != '\u{85}')
            .to_lowercase();
        let mut result = vec![];
        for &w in &self.works {
            if !include_deleted && w["status"] == "deleted" {
                continue;
            }
            if !query.is_empty() {
                let matches = |s: &str| s.to_lowercase().contains(&query);
                let mut found = matches(w["title"].as_str().ok_or(Error::InvalidRecord)?)
                    || matches(w["description"].as_str().unwrap_or_default());
                if let Some(tags) = w["tags"].as_array() {
                    for t in tags {
                        found |= matches(t.as_str().ok_or(Error::InvalidRecord)?);
                    }
                } else if !w["tags"].is_null() {
                    return Err(Error::InvalidRecord);
                }
                if !found {
                    continue;
                }
            }
            result.push(w);
        }
        Ok(result)
    }
    fn available(&self, id: &str, requested: &[&str]) -> Result<()> {
        for &other in &self.works {
            if other["workId"] == id || other["status"] == "deleted" {
                continue;
            }
            if requested.contains(&text(&other["slug"])?)
                || aliases(other)?.iter().any(|s| requested.contains(s))
            {
                return Err(Error::SlugConflict);
            }
        }
        Ok(())
    }

    /// Input is a complete host-validated Work, never a raw request body.
    pub fn create(&self, input: &Value) -> Result<Proposal> {
        if input["tenantId"] != self.scope.tenant || input["creatorId"] != self.scope.creator {
            return Err(Error::Denied);
        }
        let id = text(&input["workId"])?;
        if self.get(id).is_ok() {
            return Err(Error::RevisionConflict);
        }
        let slug = text(&input["slug"])?;
        self.available(id, &[slug])?;
        let mut work = input.clone();
        let values = work.as_object_mut().ok_or(Error::InvalidRecord)?;
        values.remove("archivedAt");
        values.remove("deletedAt");
        work["status"] = json!("draft");
        work["revision"] = json!(1);
        work["slugHistory"] = json!([slug]);
        Ok(Proposal {
            expected_revision: None,
            work,
        })
    }

    /// The proposed record comes from the host's trusted edit operation.
    /// Original identity, creation time and every historical slug are
    /// retained. Restoring a deleted record reacquires all its aliases.
    pub fn revise(&self, id: &str, proposed: &Value, now: &str) -> Result<Proposal> {
        let old = self.get(id)?;
        if ["tenantId", "creatorId", "workId"]
            .iter()
            .any(|k| old[*k] != proposed[*k])
        {
            return Err(Error::Immutable);
        }
        let revision = old["revision"]
            .as_u64()
            .filter(|v| *v > 0 && *v < 9_007_199_254_740_991)
            .ok_or(Error::InvalidRecord)?;
        if now.is_empty() || !old["createdAt"].is_string() {
            return Err(Error::InvalidRecord);
        }
        let was = text(&old["slug"])?;
        let slug = text(&proposed["slug"])?;
        let mut history = aliases(old)?;
        history.extend([was, slug]);
        let mut seen = HashSet::new();
        history.retain(|v| seen.insert(*v));
        let status = text(&proposed["status"])?;
        if status != "deleted" {
            if old["status"] == "deleted" {
                self.available(id, &history)?
            } else if was != slug {
                self.available(id, &[slug])?
            }
        }
        let mut next = proposed.clone();
        let object = next.as_object_mut().ok_or(Error::InvalidRecord)?;
        object.remove("archivedAt");
        object.remove("deletedAt");
        next["slugHistory"] = json!(history);
        next["revision"] = json!(revision + 1);
        next["createdAt"] = old["createdAt"].clone();
        next["updatedAt"] = json!(now);
        match status {
            "archived" => next["archivedAt"] = json!(now),
            "deleted" => next["deletedAt"] = json!(now),
            _ => {}
        }
        Ok(Proposal {
            expected_revision: Some(revision),
            work: next,
        })
    }
}

fn aliases(work: &Value) -> Result<Vec<&str>> {
    match work.get("slugHistory") {
        None | Some(Value::Null) => Ok(vec![]),
        Some(v) => v
            .as_array()
            .ok_or(Error::InvalidRecord)?
            .iter()
            .map(text)
            .collect(),
    }
}

/// Equivalent to core's contentAvailabilityFor. The caller must have
/// authorized the Work and joined its own assets in the current cell.
/// A delivery state is never a grant or proof of provider access.
pub fn content_availability(work: &Value, assets: &[Value]) -> &'static str {
    if assets.is_empty() {
        return if work["origin"]["type"] == "import"
            && work["origin"]["remoteId"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        {
            "external_reference"
        } else {
            "metadata_only"
        };
    }
    let mut fallback = "external_reference";
    for asset in assets {
        if asset["status"] == "ready" && asset["storage"]["mode"] == "hosted" {
            if asset["metadata"]["sourceCopyQuality"] != "display_copy" {
                return "original_hosted";
            }
            fallback = "display_copy";
        }
    }
    fallback
}
