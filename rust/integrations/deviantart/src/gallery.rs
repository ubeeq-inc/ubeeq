//! Plan placement for one Work on one authorized account. Public inputs
//! describe persisted records. Do not pass request bodies as inventory.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod membership;
pub use membership::Membership;
mod placement;
pub use placement::{Mode, Placement, Target};
mod edits;
pub use edits::Edit;
mod drafts;
pub use drafts::{Draft, DraftRequest};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidRecord,
    Metadata(crate::metadata::Error),
    WrongScope,
    UnavailableWork,
    UnverifiedGallery,
    AmbiguousMove,
    ManagedOrRemoved,
    InProgress { galleries: Vec<String> },
    InvalidAddition,
    InvalidRemoval,
    EditConflict,
    SeparateCopiesRequired,
    BusyEdit,
    PreviewRequiresRegular,
    ConflictingCopy,
    ManagedCopy,
    AmbiguousIntent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desired {
    Live,
    Draft,
}

impl Desired {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Draft => "draft",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Regular,
    Premium,
    WatchersOnly,
    Unverified,
}

impl Access {
    /// Infer restrictions from provider metadata, never a gallery label.
    pub fn observed(metadata: &Value, inherited: Self) -> Self {
        let Some(info) = metadata["premium_folder_data"]
            .as_object()
            .filter(|v| !v.is_empty())
        else {
            return inherited;
        };
        let name = info
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.contains("watch") {
            Self::WatchersOnly
        } else if name.contains("premium") || name.contains("paid") {
            Self::Premium
        } else if matches!(name.as_str(), "regular" | "none" | "public") {
            inherited
        } else {
            Self::Unverified
        }
    }

    fn from_row(row: &Value) -> Self {
        if row["syncStatus"] == "missing"
            || !row["deletedAt"].is_null()
            || matches!(row["availability"].as_str(), Some("uncertain" | "removed"))
        {
            return Self::Unverified;
        }
        match row["accessType"].as_str() {
            Some("regular") => Self::Regular,
            Some("premium") => Self::Premium,
            Some("watchers_only") => Self::WatchersOnly,
            _ => Self::Unverified,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub work: &'a str,
    pub account: &'a str,
}

/// Pass every page in read order. Gallery, remote publication and job
/// inventories belong to the account. Canonical publications and intents
/// belong to the Work, including any other destinations for that Work.
#[derive(Clone, Copy, Default)]
pub struct Records<'a> {
    pub galleries: &'a [Value],
    pub remote: &'a [Value],
    pub jobs: &'a [Value],
    pub publications: &'a [Value],
    pub intents: &'a [Value],
}

struct Remote<'a> {
    id: &'a str,
    row: &'a Value,
    membership: Membership,
}

pub struct Inventory<'a> {
    scope: Scope<'a>,
    galleries: BTreeMap<&'a str, &'a Value>,
    remote: Vec<Remote<'a>>,
    busy: BTreeSet<&'a str>,
    publications: Vec<&'a Value>,
    intents: Vec<&'a Value>,
    records: Records<'a>,
}

pub(crate) fn valid(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}
fn key<'a>(v: &'a Value, field: &str) -> Result<&'a str> {
    v[field]
        .as_str()
        .filter(|s| valid(s))
        .ok_or(Error::InvalidRecord)
}
fn ids(value: &Value) -> Result<Vec<String>> {
    if value.is_null() {
        return Ok(vec![]);
    }
    value
        .as_array()
        .ok_or(Error::InvalidRecord)?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| valid(s))
                .map(str::to_owned)
                .ok_or(Error::InvalidRecord)
        })
        .collect()
}
fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut result = Vec::new();
    for v in values {
        if !result.contains(&v) {
            result.push(v);
        }
    }
    result
}

impl Scope<'_> {
    pub(crate) fn check_external(&self, row: &Value) -> Result<()> {
        if row["externalAccountId"] != self.account
            || row.get("platform").is_some_and(|p| p != "deviantart")
            || row.get("tenantId").is_some_and(|v| v != self.tenant)
            || !row["contentRestoreId"].is_null()
        {
            return Err(Error::WrongScope);
        }
        Ok(())
    }
    pub(crate) fn check_work(&self, row: &Value) -> Result<()> {
        if row["tenantId"] != self.tenant
            || row["creatorId"] != self.creator
            || row["workId"] != self.work
            || !row["contentRestoreId"].is_null()
        {
            return Err(Error::WrongScope);
        }
        Ok(())
    }
    fn selected(&self, row: &Value) -> bool {
        row["destination"] == "deviantart" && row["integrationAccountId"] == self.account
    }
}

impl<'a> Inventory<'a> {
    /// This checks record identity and duplicate keys. The host must also
    /// verify the actor, cell, account subject and current grant before
    /// loading these rows and at each conditional commit.
    pub fn load(scope: Scope<'a>, records: Records<'a>) -> Result<Self> {
        if ![scope.tenant, scope.creator, scope.work, scope.account]
            .into_iter()
            .all(valid)
        {
            return Err(Error::WrongScope);
        }
        let mut galleries = BTreeMap::new();
        for g in records.galleries {
            scope.check_external(g)?;
            if galleries
                .insert(key(g, "externalCollectionExternalId")?, g)
                .is_some()
            {
                return Err(Error::InvalidRecord);
            }
        }
        let mut remote = Vec::new();
        let mut seen = BTreeSet::new();
        for r in records.remote {
            scope.check_external(r)?;
            let id = key(r, "externalPublicationId")?;
            if !seen.insert(id) {
                return Err(Error::InvalidRecord);
            }
            if r["assetId"] == scope.work && key(r, "syncStatus")? != "deleted" {
                remote.push(Remote {
                    id,
                    row: r,
                    membership: Membership::stored(r)?,
                });
            }
        }
        let mut busy = BTreeSet::new();
        for job in records.jobs {
            scope.check_external(job)?;
            if matches!(
                key(job, "status")?,
                "queued" | "processing" | "retry_scheduled" | "rate_limited"
            ) && let Some(id) = job["payload"]["externalPublicationId"].as_str()
            {
                busy.insert(id);
            }
        }
        let mut publications = Vec::new();
        let mut intents = Vec::new();
        seen.clear();
        for p in records.publications {
            scope.check_work(p)?;
            let id = key(p, "publicationId")?;
            if !seen.insert(id) {
                return Err(Error::InvalidRecord);
            }
            if scope.selected(p) {
                key(p, "status")?;
                publications.push(p);
            } else if remote.iter().any(|r| r.id == id) {
                return Err(Error::WrongScope);
            }
        }
        seen.clear();
        for i in records.intents {
            scope.check_work(i)?;
            if !seen.insert(key(i, "publicationIntentId")?) {
                return Err(Error::InvalidRecord);
            }
            if scope.selected(i) {
                if !i["publicationId"].is_null() {
                    let id = key(i, "publicationId")?;
                    if records
                        .publications
                        .iter()
                        .any(|p| p["publicationId"] == id && !scope.selected(p))
                    {
                        return Err(Error::WrongScope);
                    }
                }
                ids(&i["galleryExternalCollectionIds"])?;
                intents.push(i);
            } else if let Some(id) = i["publicationId"].as_str()
                && (publications.iter().any(|p| p["publicationId"] == id)
                    || remote.iter().any(|r| r.id == id))
            {
                return Err(Error::WrongScope);
            }
        }
        Ok(Self {
            scope,
            galleries,
            remote,
            busy,
            publications,
            intents,
            records,
        })
    }

    pub fn access(&self, id: &str) -> Access {
        self.galleries
            .get(id)
            .map_or(Access::Unverified, |g| Access::from_row(g))
    }
    fn regular(&self, id: &str) -> bool {
        self.access(id) == Access::Regular
    }
    fn exclusive(&self, id: &str) -> bool {
        matches!(self.access(id), Access::WatchersOnly | Access::Premium)
    }
    fn canonical(&self, id: &str) -> Option<&'a Value> {
        self.publications
            .iter()
            .copied()
            .find(|p| p["publicationId"] == id)
    }
    fn intent(&self, id: Option<&str>) -> Option<&'a Value> {
        self.intents
            .iter()
            .copied()
            .find(|i| i["publicationId"].as_str() == id)
    }
    fn active(&self) -> impl Iterator<Item = &'a Value> {
        self.publications
            .iter()
            .copied()
            .filter(|p| p["status"] != "removed")
    }
    fn busy(&self, p: &Value) -> bool {
        !p["copy"].is_null()
            || matches!(
                p["status"].as_str(),
                Some("queued" | "publishing" | "updating")
            )
            || p["publicationId"]
                .as_str()
                .is_some_and(|id| self.busy.contains(id))
    }
}
