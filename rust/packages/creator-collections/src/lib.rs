//! Pure compatibility commands for a Creator's collection library.
//!
//! The host supplies authorized, cell-local snapshots and commits the
//! returned proposals conditionally. See the package README for the
//! storage and authorization requirements.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub mod defaults;
pub mod destinations;
pub mod mapping;
pub mod plan;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Missing,
    ImmutableOwner,
    DuplicateSlug,
    UnsupportedCover,
    InvalidCover,
    InvalidWorks,
    /// A host supplied an incomplete or inconsistent storage record.
    InvalidRecord,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::Denied => "access_denied",
            Self::Missing => "not_found",
            Self::ImmutableOwner => "immutable_owner",
            Self::DuplicateSlug => "slug_conflict",
            Self::UnsupportedCover | Self::InvalidCover => "invalid_cover",
            Self::InvalidWorks => "invalid_works",
            Self::InvalidRecord => "invalid_record",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Denied => "Creator content access denied.",
            Self::Missing => "Collection not found.",
            Self::ImmutableOwner => "Collection ownership cannot be changed.",
            Self::DuplicateSlug => "Collection slug is already in use.",
            Self::UnsupportedCover => {
                "Validated collection covers are unavailable in this adapter."
            }
            Self::InvalidCover => "Choose an active private asset owned by this Creator.",
            Self::InvalidWorks => "Choose Works owned by this Creator.",
            Self::InvalidRecord => "Collection data is unavailable.",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A missing asset and an adapter that cannot check it are distinct.
#[derive(Clone, Copy)]
pub enum Cover<'a> {
    Unsupported,
    Checked(Option<&'a Value>),
}

/// The current and historical slugs must be reserved atomically by the host.
/// A snapshot check provides early conflict reporting for older adapters.
#[derive(Clone, Copy)]
pub enum Slugs<'a> {
    ReservedOnCommit,
    Snapshot(&'a [Value]),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    /// Write these rows in one transaction, removing obsolete members.
    pub members: Vec<Value>,
    /// Original compatibility response. Never persist the joined workIds.
    pub view: Value,
}

fn key<'a>(item: &'a Value, field: &str) -> Result<&'a str> {
    item[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidRecord)
}
fn history(row: &Value) -> Result<Vec<&str>> {
    let mut result = Vec::new();
    if !row["slugHistory"].is_null() {
        for slug in row["slugHistory"].as_array().ok_or(Error::InvalidRecord)? {
            result.push(slug.as_str().ok_or(Error::InvalidRecord)?);
        }
    }
    result.push(key(row, "slug")?);
    Ok(result)
}

/// Retain the first occurrence, as in the original JavaScript Set. Use
/// ECMAScript whitespace, including the byte order mark and excluding NEL.
pub fn work_ids<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .map(|s| s.trim_matches(|c: char| c == '\u{feff}' || c != '\u{85}' && c.is_whitespace()))
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy)]
pub struct Scope<'a> {
    tenant: &'a str,
    creator: &'a str,
}
impl<'a> Scope<'a> {
    /// Pass the result of the host's current actor and home-cell check.
    /// Never derive this decision from a request field.
    pub fn authorize(tenant: &'a str, creator: &'a str, allowed: bool) -> Result<Self> {
        if !allowed || tenant.trim().is_empty() || creator.trim().is_empty() {
            return Err(Error::Denied);
        }
        Ok(Self { tenant, creator })
    }

    fn owns(&self, row: &Value) -> bool {
        row["tenantId"] == self.tenant && row["creatorId"] == self.creator
    }

    pub fn get<'r>(&self, id: &str, row: Option<&'r Value>) -> Result<&'r Value> {
        let value = row
            .filter(|r| !id.is_empty() && r["tenantId"] == self.tenant && r["collectionId"] == id)
            .ok_or(Error::Missing)?;
        if !self.owns(value) {
            return Err(Error::Denied);
        }
        Ok(value)
    }

    /// Apply before joining memberships. Retain the host's list order.
    pub fn visible(&self, row: &Value, include_deleted: bool) -> bool {
        self.owns(row) && (include_deleted || row["status"] != "deleted")
    }

    fn cover(&self, row: &Value, cover: Cover<'_>) -> Result<()> {
        if row["coverAssetId"].is_null() || row["coverAssetId"] == "" {
            return Ok(());
        }
        let Cover::Checked(found) = cover else {
            return Err(Error::UnsupportedCover);
        };
        let id = key(row, "coverAssetId")?;
        if !found.is_some_and(|asset| {
            self.owns(asset)
                && asset["assetId"] == id
                && asset["status"].is_string()
                && asset["status"] != "deleted"
                && asset["storage"]["scope"] == "private"
        }) {
            return Err(Error::InvalidCover);
        }
        Ok(())
    }

    /// Supply a complete, normalized proposed record. For an edit, only
    /// the stored record can establish ownership of an earlier alias.
    fn prepare(
        &self,
        previous: &Value,
        proposed: &Value,
        cover: Cover<'_>,
        slugs: Slugs<'_>,
    ) -> Result<Value> {
        let id = key(proposed, "collectionId")?;
        self.get(id, Some(previous))?;
        if !self.owns(proposed) {
            return Err(Error::ImmutableOwner);
        }
        self.cover(proposed, cover)?;
        let mut aliases = history(previous)?;
        aliases.push(key(proposed, "slug")?);
        let mut requested = HashSet::new();
        aliases.retain(|slug| requested.insert(*slug));
        if proposed["status"] != "deleted"
            && let Slugs::Snapshot(existing) = slugs
        {
            for row in existing {
                if self.visible(row, false)
                    && key(row, "collectionId")? != id
                    && history(row)?.iter().any(|s| requested.contains(s))
                {
                    return Err(Error::DuplicateSlug);
                }
            }
        }
        let mut next = proposed.clone();
        next["slugHistory"] = json!(aliases);
        Ok(next)
    }

    /// The caller chooses a new id, assigns immutable scope and supplies
    /// its own draft defaults, timestamps and canonical slug.
    pub fn create(&self, proposed: &Value, cover: Cover<'_>, slugs: Slugs<'_>) -> Result<Value> {
        if !self.owns(proposed) {
            return Err(Error::Denied);
        }
        self.prepare(proposed, proposed, cover, slugs)
    }

    pub fn update(
        &self,
        previous: &Value,
        proposed: &Value,
        cover: Cover<'_>,
        slugs: Slugs<'_>,
    ) -> Result<Value> {
        self.prepare(previous, proposed, cover, slugs)
    }

    /// Soft deletion never discards historical metadata or membership.
    pub fn remove(&self, previous: &Value, now: &str) -> Result<Value> {
        self.get(key(previous, "collectionId")?, Some(previous))?;
        let mut next = previous.clone();
        next["status"] = json!("deleted");
        next["deletedAt"] = json!(now);
        next["updatedAt"] = json!(now);
        Ok(next)
    }

    pub fn replace(
        &self,
        row: &Value,
        requested: &[String],
        works: &[Value],
        now: &str,
    ) -> Result<Replacement> {
        let id = key(row, "collectionId")?;
        self.get(id, Some(row))?;
        if row["status"] == "deleted" {
            return Err(Error::Missing);
        }
        let ids = work_ids(requested.iter().map(String::as_str));
        let mut available = HashMap::new();
        for work in works {
            if let Some(key) = work["workId"].as_str()
                && self.owns(work)
                && available.insert(key, work).is_some()
            {
                return Err(Error::InvalidWorks);
            }
        }
        let mut members = Vec::with_capacity(ids.len());
        for (position, work) in ids.iter().enumerate() {
            if !available
                .get(work.as_str())
                .is_some_and(|r| r["status"].is_string() && r["status"] != "deleted")
            {
                return Err(Error::InvalidWorks);
            }
            members
                .push(json!({"collectionId":id,"workId":work,"position":position,"addedAt":now}));
        }
        let mut view = row.clone();
        view["workIds"] = json!(ids);
        Ok(Replacement { members, view })
    }
}
