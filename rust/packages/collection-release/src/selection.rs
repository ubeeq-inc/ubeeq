//! Freeze an explicit collection publication selection. The caller supplies
//! current authorized members and resolved destinations from one cell.
//! Neither a selection nor an accepted dispatch is evidence of publication.
use crate::{
    capture::{Inventory, Mode, Scope},
    field, identity, manifest,
    plans::PlanError,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use ubeeq_runtime_contracts::identity::fingerprint;
mod dispatch;
pub use dispatch::worker::{Source, Step};

type Result<T> = std::result::Result<T, PlanError>;
const fn invalid(message: &'static str) -> PlanError {
    PlanError {
        code: "INVALID_INPUT",
        message,
    }
}
const SOURCE: PlanError = PlanError {
    code: "SOURCE_CHANGED",
    message: "A selected Work is unavailable for this Creator.",
};
const CHANGED: PlanError = PlanError {
    code: "SOURCE_CHANGED",
    message: "A selected publication or destination changed. Review the collection again.",
};
const BAD: PlanError = invalid("Choose a bounded set of publication destinations.");
const LIMIT: usize = 10_000;

#[derive(Debug, PartialEq)]
pub struct Proposal {
    pub collection: Value,
    pub organization: Value,
}
#[derive(Debug, PartialEq)]
pub struct Reviewed {
    pub requirements: Vec<Value>,
    pub operations: Vec<Value>,
}

fn key<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    field(v, k).map_err(|_| BAD)
}
fn optional<'a>(v: &'a Value, k: &str) -> Result<Option<&'a str>> {
    v.get(k)
        .filter(|n| !n.is_null())
        .map(|_| key(v, k))
        .transpose()
}
fn list<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    v[k].as_array().map(Vec::as_slice).ok_or(BAD)
}
fn advance(v: &mut Value) -> Result<()> {
    let n = v
        .get("revision")
        .map_or(Some(0), Value::as_u64)
        .filter(|n| *n < 9_007_199_254_740_991)
        .ok_or(CHANGED)?;
    v["revision"] = json!(n + 1);
    Ok(())
}
fn choices<'a>(input: &'a Value, members: &HashSet<&str>) -> Result<Option<&'a [Value]>> {
    if input.get("selectedDestinations").is_none() {
        return Ok(None);
    }
    let items = list(input, "selectedDestinations")?;
    if items.len() > LIMIT {
        return Err(BAD);
    }
    for item in items {
        if !members.contains(key(item, "workId")?) {
            return Err(SOURCE);
        }
        key(item, "destination")?;
        optional(item, "integrationAccountId")?;
        optional(item, "publicationId")?;
    }
    Ok(Some(items))
}
fn strings(rows: &[Value]) -> Result<HashSet<&str>> {
    rows.iter()
        .map(|v| identity(v.as_str().ok_or(BAD)?).map_err(|_| BAD))
        .collect()
}

impl Scope<'_> {
    fn native_choice(&self, p: &str) -> bool {
        self.native_provider == p || self.native_destinations.iter().any(|a| a == p)
    }

    /// Create the next collection and organization documents in memory.
    /// The host checks membership first and commits only the confirmed
    /// snapshot under the unchanged original revisions.
    pub fn propose(&self, organization: &Value, input: &Value) -> Result<Proposal> {
        if self.collection["creatorId"] != self.creator
            || self.collection["tenantId"] != self.tenant
            || self.collection["status"] == "deleted"
            || organization
                .get("creatorId")
                .is_some_and(|id| id != self.creator)
            || organization
                .get("tenantId")
                .is_some_and(|id| id != self.tenant)
        {
            return Err(SOURCE);
        }
        let id = key(self.collection, "collectionId")?;
        let work_ids = list(input, "workIds")?;
        let members = strings(work_ids)?;
        if work_ids.len() > LIMIT || members.len() != work_ids.len() {
            return Err(SOURCE);
        }
        let mut incoming = Vec::new();
        let mut seen = HashSet::new();
        for d in choices(input, &members)?.unwrap_or_default() {
            let work = key(d, "workId")?;
            if self.native_choice(key(d, "destination")?) && seen.insert(work) {
                incoming.push(work);
            }
        }
        let mut collection = self.collection.clone();
        advance(&mut collection)?;
        if !organization.is_object() {
            return Err(CHANGED);
        }
        let mut organization = organization.clone();
        let publications = organization["publications"].as_array_mut().ok_or(CHANGED)?;
        for row in publications.iter_mut().filter(|r| {
            r["collectionId"] == id
                && r["destination"] == self.native_provider
                && matches!(r["release"].as_str(), Some("published" | "scheduled"))
        }) {
            let prior = strings(list(row, "releasedWorkIds")?)?;
            let extra: Vec<_> = incoming
                .iter()
                .filter(|w| !prior.contains(**w))
                .copied()
                .collect();
            if extra.is_empty() {
                continue;
            }
            row["releasedWorkIds"]
                .as_array_mut()
                .ok_or(CHANGED)?
                .extend(extra.iter().map(|s| json!(s)));
            if row["scope"] == "selected" {
                let selected = strings(list(row, "selectedWorkIds")?)?;
                let additions: Vec<_> = extra
                    .into_iter()
                    .filter(|w| !selected.contains(*w))
                    .map(|w| json!(w))
                    .collect();
                row["selectedWorkIds"]
                    .as_array_mut()
                    .ok_or(CHANGED)?
                    .extend(additions);
            }
            advance(row)?;
        }
        advance(&mut organization)?;
        Ok(Proposal {
            collection,
            organization,
        })
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Channel<'a> {
    Native,
    Website(&'a str),
    Forum(&'a str),
    External(&'a str, Option<&'a str>),
}

fn placeholder(creator: &str, collection: &Value, choice: &Value, work: &Value) -> Result<Value> {
    let id = key(collection, "collectionId")?;
    let account = optional(choice, "integrationAccountId")?;
    let publication = optional(choice, "publicationId")?
        .map(str::to_owned)
        .unwrap_or_else(|| format!("unverified:{}", fingerprint(choice)));
    let fallback = format!("native:{creator}");
    let target = json!({"provider":choice["destination"],"accountId":account.unwrap_or(creator),
        "connectionId":account.unwrap_or(&fallback),"targetId":account.unwrap_or(id),"postType":"collection"});
    let revision = |v: &Value| match v {
        Value::String(s) => identity(s).map(str::to_string).map_err(|_| SOURCE),
        _ => v.as_u64().map(|n| n.to_string()).ok_or(SOURCE),
    };
    let result = fingerprint(&json!([publication, target, work["revision"]]));
    Ok(
        json!({"kind":"adapter","required":true,"audience":"unknown","resultId":result,
        "workId":work["workId"],"publicationId":publication,"target":target,"placementId":id,
        "contentRevision":revision(&work["revision"])?,"collectionRevision":revision(&collection["revision"])?}),
    )
}

type Sites<'a> = HashMap<(&'a str, &'a str), &'a crate::capture::Website<'a>>;

impl Scope<'_> {
    /// Capture current copies for the proposed state. Work IDs must match
    /// the exact authorized inventory. Keep unselected copies as optional,
    /// since a link may still depend on them. An unsupported adapter can
    /// hold a release, but can never authorize a write.
    pub fn review(&self, input: &Value, data: Inventory<'_>) -> Result<Reviewed> {
        let ids = list(input, "workIds")?;
        let members = strings(ids)?;
        if ids.len() > LIMIT || members.len() != ids.len() || data.works.len() != ids.len() {
            return Err(SOURCE);
        }
        if data
            .works
            .iter()
            .any(|w| w["status"] == "deleted" || !w["deletedAt"].is_null())
        {
            return Err(SOURCE);
        }
        let works = data
            .works
            .iter()
            .map(|w| Ok((key(w, "workId")?, *w)))
            .collect::<Result<HashMap<_, _>>>()?;
        if members.iter().any(|id| !works.contains_key(id)) {
            return Err(SOURCE);
        }
        let mut sites = Sites::new();
        for site in data.websites {
            let pair = (key(site.records.target, "id")?, key(site.gallery, "id")?);
            if sites.insert(pair, site).is_some() {
                return Err(CHANGED);
            }
        }
        let mut rows = self
            .capture(Mode::Current, data)
            .map_err(|_| CHANGED)?
            .requirements;
        if let Some(selected) = choices(input, &members)? {
            self.select(&mut rows, selected, &works, &sites)?;
        }
        let operations = dispatch::validate(input, &works, &rows, &sites)?;
        Ok(Reviewed {
            requirements: rows,
            operations,
        })
    }

    fn select(
        &self,
        rows: &mut Vec<Value>,
        selected: &[Value],
        works: &HashMap<&str, &Value>,
        sites: &Sites<'_>,
    ) -> Result<()> {
        let prefix = format!(
            "discord-collection:{}:",
            key(self.collection, "collectionId")?
        );
        let mut index: HashMap<(_, Channel<'_>), Vec<usize>> = HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            let work = key(row, "workId")?;
            let target = &row["target"];
            let channel = match key(row, "kind")? {
                "native" => Channel::Native,
                "website" => Channel::Website(
                    sites
                        .get(&(key(target, "targetId")?, key(row, "placementId")?))
                        .ok_or(CHANGED)?
                        .destination,
                ),
                "collection_forum" => Channel::Forum(
                    key(row, "publicationId")?
                        .strip_prefix(&prefix)
                        .and_then(|s| s.strip_suffix(&format!(":{work}")))
                        .ok_or(CHANGED)?,
                ),
                _ => {
                    Channel::External(key(target, "provider")?, Some(key(target, "connectionId")?))
                }
            };
            index.entry((work, channel)).or_default().push(i);
        }
        // A stand-alone channel can require an adapter without being
        // a collection forum. A configured but no longer authorized
        // forum must never silently fall back to that adapter.
        let forums = self.collection["discordConnections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["destinationId"].as_str())
            .collect::<HashSet<_>>();
        let mut required = HashSet::new();
        let mut unknown = vec![];
        for d in selected {
            let work = key(d, "workId")?;
            let account = optional(d, "integrationAccountId")?;
            let publication = optional(d, "publicationId")?;
            let name = key(d, "destination")?;
            let channel = match name {
                p if self.native_choice(p) => Channel::Native,
                "website" => Channel::Website(account.ok_or(CHANGED)?),
                "discord" if account.is_some_and(|id| forums.contains(id)) => {
                    Channel::Forum(account.ok_or(CHANGED)?)
                }
                _ => Channel::External(name, account),
            };
            let Some(copies) = index.get(&(work, channel)) else {
                if self.native_choice(name)
                    || name == "website"
                    || (name == "discord" && account.is_some_and(|id| forums.contains(id)))
                {
                    return Err(CHANGED);
                }
                unknown.push(placeholder(
                    self.creator,
                    self.collection,
                    d,
                    works.get(work).ok_or(SOURCE)?,
                )?);
                continue;
            };
            let mut matched = false;
            for &i in copies {
                if rows[i]["kind"] == "collection_forum"
                    || publication.is_none_or(|id| rows[i]["publicationId"] == id)
                {
                    required.insert(i);
                    matched = true;
                }
            }
            if !matched {
                return Err(CHANGED);
            }
        }
        drop(index);
        for (i, row) in rows.iter_mut().enumerate() {
            row["required"] = json!(required.contains(&i));
        }
        rows.extend(unknown);
        let mut checked = manifest::Requirements::default();
        for row in rows.iter() {
            checked.check(row)?;
        }
        Ok(())
    }
}
