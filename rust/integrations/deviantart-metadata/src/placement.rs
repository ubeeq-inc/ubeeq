//! Evidence for replacing the gallery list of a published deviation.
//!
//! The caller verifies identity, origin, freshness and authorization.
//! Only pass raw, bounded provider responses for one authenticated account.
//! A partial page or an ambiguous value does not authorize a change.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSelection,
    InvalidObservation,
    Incomplete,
    Changed,
    Budget,
}

fn id(value: &Value) -> Result<String, Error> {
    value
        .as_str()
        .filter(|s| {
            (1..=200).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .map(str::to_ascii_lowercase)
        .ok_or(Error::InvalidObservation)
}

fn folder(row: &Value) -> Result<String, Error> {
    if row.is_string() {
        return id(row);
    }
    let mut keys = ["folderid", "uuid", "id"]
        .into_iter()
        .filter_map(|k| row.get(k));
    let first = id(keys.next().ok_or(Error::InvalidObservation)?)?;
    for other in keys {
        if id(other)? != first {
            return Err(Error::InvalidObservation);
        }
    }
    Ok(first)
}

fn flag(value: &Value) -> Result<bool, Error> {
    if let Some(v) = value.as_bool() {
        return Ok(v);
    }
    if let Some(n) = value.as_u64()
        && n <= 1
    {
        return Ok(n == 1);
    }
    match value.as_str().map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "true" | "yes") => Ok(true),
        Some("0" | "false" | "no") => Ok(false),
        _ => Err(Error::InvalidObservation),
    }
}

fn inspect(row: &Value, expected: &BTreeSet<String>) -> Result<bool, Error> {
    let mut complete = false;
    for part in std::iter::once(row).chain(row.get("submission").filter(|v| !v.is_null())) {
        if !part.is_object() {
            return Err(Error::InvalidObservation);
        }
        for field in [
            "is_deleted",
            "is_blocked",
            "is_featured",
            "feature",
            "has_more_galleries",
        ] {
            if let Some(v) = part.get(field)
                && flag(v)?
            {
                return Err(Error::Changed);
            }
        }
        if matches!(
            part["tier_access"].as_str(),
            Some("locked" | "locked-subscribed")
        ) {
            return Err(Error::Changed);
        }
        for field in [
            "galleryids",
            "gallery_folders",
            "galleries",
            "collectionExternalIds",
        ] {
            let Some(value) = part.get(field) else {
                continue;
            };
            let values = value.as_array().ok_or(Error::InvalidObservation)?;
            if values.len() > 160 {
                return Err(Error::Budget);
            }
            let mut actual = BTreeSet::new();
            for entry in values {
                if entry["name"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("featured"))
                {
                    return Err(Error::Changed);
                }
                if !actual.insert(folder(entry)?) {
                    return Err(Error::InvalidObservation);
                }
            }
            if &actual != expected {
                return Err(Error::Changed);
            }
            complete = true;
        }
        // A single gallery can contradict a complete list but cannot
        // establish that no other gallery contains the deviation.
        for field in ["folderid", "gallery_folder_id"] {
            if let Some(v) = part.get(field)
                && !expected.contains(&id(v)?)
            {
                return Err(Error::Changed);
            }
        }
    }
    Ok(complete)
}

/// Verify all gallery lists on a fresh summary and its matched metadata
/// row. Ordering is immaterial. The inputs must refer to the same verified
/// publication. Neither input may have been merged with a saved snapshot.
/// This contract does not add or remove Featured placement.
pub fn verify_membership(expected: &Value, summary: &Value, metadata: &Value) -> Result<(), Error> {
    let list = expected
        .as_array()
        .filter(|a| (1..=160).contains(&a.len()))
        .ok_or(Error::InvalidSelection)?;
    let mut ids = BTreeSet::new();
    for value in list {
        if !ids.insert(id(value).map_err(|_| Error::InvalidSelection)?) {
            return Err(Error::InvalidSelection);
        }
    }
    let first = inspect(summary, &ids)?;
    let second = inspect(metadata, &ids)?;
    if !first && !second {
        return Err(Error::Incomplete);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Audience {
    Regular,
    Premium,
    WatchersOnly,
    Unknown,
}

impl Audience {
    fn child(self, row: &Value) -> Self {
        let Some(data) = row.get("premium_folder_data").filter(|v| !v.is_null()) else {
            return self;
        };
        if data.as_object().is_some_and(|o| o.is_empty()) {
            return self;
        }
        let value = match data["type"]
            .as_str()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("regular" | "none" | "public") => return self,
            Some("premium" | "paid") => Self::Premium,
            Some("watchers" | "watchers_only" | "watchers-only") => Self::WatchersOnly,
            _ => Self::Unknown,
        };
        if self == Self::Regular || self == value {
            value
        } else {
            Self::Unknown
        }
    }
}

/// Inspect one bounded sequence of gallery-folder pages. The review
/// consumes each page so a failed traversal cannot be resumed past a gap.
#[derive(Debug)]
pub struct AccessReview {
    targets: BTreeMap<String, Audience>,
    seen: BTreeSet<String>,
    offset: u64,
    pages: u16,
}

impl AccessReview {
    /// Each reviewed target has an `id` and one `access` value from
    /// `regular`, `premium` or `watchers_only`. Include removed galleries.
    pub fn new(targets: &Value) -> Result<Self, Error> {
        let list = targets
            .as_array()
            .filter(|v| (1..=160).contains(&v.len()))
            .ok_or(Error::InvalidSelection)?;
        let mut expected = BTreeMap::new();
        for target in list {
            let access = match target["access"].as_str() {
                Some("regular") => Audience::Regular,
                Some("premium") => Audience::Premium,
                Some("watchers_only") => Audience::WatchersOnly,
                _ => return Err(Error::InvalidSelection),
            };
            let key = id(&target["id"]).map_err(|_| Error::InvalidSelection)?;
            if expected.insert(key, access).is_some() {
                return Err(Error::InvalidSelection);
            }
        }
        Ok(Self {
            targets: expected,
            seen: BTreeSet::new(),
            offset: 0,
            pages: 0,
        })
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }

    fn visit(
        &mut self,
        rows: &[Value],
        parent: Option<&str>,
        inherited: Audience,
        depth: u8,
    ) -> Result<(), Error> {
        if depth > 10 {
            return Err(Error::Budget);
        }
        for row in rows {
            if self.seen.len() >= 10000 {
                return Err(Error::Budget);
            }
            if !row.is_object() {
                return Err(Error::InvalidObservation);
            }
            let key = folder(row)?;
            if !self.seen.insert(key.clone()) {
                return Err(Error::InvalidObservation);
            }
            let mut access = inherited.child(row);
            for field in ["parent", "parent_folderid", "parent_id"] {
                if let Some(v) = row
                    .get(field)
                    .filter(|v| !v.is_null() && v.as_str() != Some(""))
                    && Some(id(v)?.as_str()) != parent
                {
                    // A flat child without its enclosing folder provides
                    // no evidence of the inherited audience.
                    access = Audience::Unknown;
                }
            }
            if let Some(value) = row.get("access_type") {
                let declared = match value.as_str() {
                    Some("regular") => Audience::Regular,
                    Some("premium") => Audience::Premium,
                    Some("watchers_only") => Audience::WatchersOnly,
                    _ => Audience::Unknown,
                };
                if declared != access {
                    access = Audience::Unknown
                }
            }
            for (k, expected) in [
                ("is_premium", Audience::Premium),
                ("is_watchers_only", Audience::WatchersOnly),
            ] {
                if let Some(v) = row.get(k)
                    && flag(v)? != (access == expected)
                {
                    access = Audience::Unknown
                }
            }
            if let Some(want) = self.targets.remove(&key) {
                for k in ["is_featured", "is_scraps", "is_deleted", "is_blocked"] {
                    if let Some(v) = row.get(k)
                        && flag(v)?
                    {
                        return Err(Error::Changed);
                    }
                }
                if access == Audience::Unknown {
                    return Err(Error::Incomplete);
                }
                if access != want
                    || row["name"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case("featured"))
                {
                    return Err(Error::Changed);
                }
            }
            if let Some(children) = row
                .get("subfolders")
                .filter(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
            {
                self.visit(
                    children.as_array().ok_or(Error::InvalidObservation)?,
                    Some(&key),
                    access,
                    depth + 1,
                )?;
            }
        }
        Ok(())
    }

    /// Supply the response for `offset()`. Only `Ok(None)` establishes
    /// that every reviewed audience matched and the listing ended.
    pub fn observe(mut self, page: &Value) -> Result<Option<Self>, Error> {
        self.pages += 1;
        let rows = page["results"]
            .as_array()
            .ok_or(Error::InvalidObservation)?;
        if rows.len() > 50 {
            return Err(Error::Budget);
        }
        self.visit(rows, None, Audience::Regular, 0)?;
        if flag(page.get("has_more").ok_or(Error::Incomplete)?)? {
            if self.pages >= 200 {
                return Err(Error::Budget);
            }
            let next = &page["next_offset"];
            self.offset = next
                .as_u64()
                .or_else(|| next.as_str()?.parse().ok())
                .filter(|n| *n > self.offset && *n <= 9_007_199_254_740_991)
                .ok_or(Error::InvalidObservation)?;
            return Ok(Some(self));
        }
        if !self.targets.is_empty() {
            return Err(Error::Incomplete);
        }
        Ok(None)
    }
}
