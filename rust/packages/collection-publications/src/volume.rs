//! Expand volume membership in display order. Input rows must already
//! belong to one authenticated inventory, including its home cell.
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub tenant_id: String,
    pub creator_id: String,
    pub collection_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub updated_at: String,
    pub management_state: Option<String>,
    pub archived_at: Option<String>,
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub volume_ids: Vec<String>,
}
impl Collection {
    fn unavailable(&self) -> bool {
        self.deleted_at.as_ref().is_some_and(|s| !s.is_empty())
            || self.archived_at.as_ref().is_some_and(|s| !s.is_empty())
            || matches!(self.status.as_str(), "deleted" | "archived")
            || self.management_state.as_deref() == Some("archived")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    pub collection_id: String,
    pub work_id: String,
    pub position: u64,
    pub added_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub representation_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidInventory,
    Unavailable,
    Cycle,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self{
            Self::InvalidInventory=>"Collection membership requires reconciliation.",
            Self::Unavailable=>"Restore or remove unavailable collections from this Volume before publishing an offer.",
            Self::Cycle=>"Circular Volume contents must be repaired before purchasing.",
        })
    }
}
impl std::error::Error for Error {}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub collection_ids: Vec<String>,
    pub members: Vec<Membership>,
}

/// The caller chooses the same identifier collation as its existing
/// catalogue. Build the index once for a page of Collection summaries.
pub struct Index<'a> {
    collections: HashMap<&'a str, &'a Collection>,
    children: HashMap<&'a str, Vec<&'a str>>,
    members: HashMap<&'a str, Vec<&'a Membership>>,
}
impl<'a> Index<'a> {
    pub fn new(
        tenant: &str,
        creator: &str,
        rows: &'a [Collection],
        members: &'a [Membership],
        compare: impl Fn(&str, &str) -> Ordering,
    ) -> Result<Self, Error> {
        if tenant.is_empty() || creator.is_empty() {
            return Err(Error::InvalidInventory);
        }
        let mut index = Self {
            collections: HashMap::new(),
            children: HashMap::new(),
            members: HashMap::new(),
        };
        for row in rows {
            let id = row.collection_id.as_str();
            if row.tenant_id != tenant
                || row.creator_id != creator
                || id.is_empty()
                || index.collections.insert(id, row).is_some()
            {
                return Err(Error::InvalidInventory);
            }
            for parent in &row.volume_ids {
                index.children.entry(parent).or_default().push(id);
            }
        }
        for siblings in index.children.values_mut() {
            siblings.sort_by(|a, b| compare(a, b));
        }
        for member in members {
            if member.work_id.is_empty()
                || member.position > 9_007_199_254_740_991
                || !index
                    .collections
                    .contains_key(member.collection_id.as_str())
            {
                return Err(Error::InvalidInventory);
            }
            index
                .members
                .entry(&member.collection_id)
                .or_default()
                .push(member);
        }
        for direct in index.members.values_mut() {
            direct.sort_by_key(|m| m.position);
        }
        Ok(index)
    }

    pub fn direct(&self, id: &str) -> &[&'a Membership] {
        self.members.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    /// Direct Works first, then depth-first children. The first occurrence
    /// of a Work wins. Never inherit a child's representation pin.
    pub fn resolve(&self, id: &str) -> Result<Resolved, Error> {
        let root = self.collections.get(id).ok_or(Error::InvalidInventory)?;
        let mut output = Resolved {
            collection_ids: vec![],
            members: vec![],
        };
        if root.kind != "volume" {
            output.collection_ids.push(id.to_owned());
            output
                .members
                .extend(self.direct(id).iter().map(|m| (*m).clone()));
            return Ok(output);
        }
        let mut stack = vec![(id, false)];
        let mut active = HashSet::new();
        let mut visited = HashSet::new();
        let mut seen = HashSet::new();
        while let Some((key, leaving)) = stack.pop() {
            if leaving {
                active.remove(key);
                visited.insert(key);
                continue;
            }
            if visited.contains(key) {
                continue;
            }
            if !active.insert(key) {
                return Err(Error::Cycle);
            }
            let current = self.collections.get(key).ok_or(Error::InvalidInventory)?;
            if current.unavailable() {
                return Err(Error::Unavailable);
            }
            output.collection_ids.push(key.to_owned());
            for &member in self.direct(key) {
                if !seen.insert(&member.work_id) {
                    continue;
                }
                let item = if key == id {
                    member.clone()
                } else {
                    Membership {
                        collection_id: id.to_owned(),
                        work_id: member.work_id.clone(),
                        position: output.members.len() as u64,
                        added_at: root.updated_at.clone(),
                        representation_id: None,
                    }
                };
                output.members.push(item);
            }
            stack.push((key, true));
            if current.kind == "volume"
                && let Some(children) = self.children.get(key)
            {
                stack.extend(children.iter().rev().map(|child| (*child, false)));
            }
        }
        Ok(output)
    }
}
