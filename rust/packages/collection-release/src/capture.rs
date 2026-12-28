//! Select publication copies from one authorized collection inventory.
//! Capture is read-only. The host verifies every membership, account link
//! and website binding in the same tenant and cell. Missing native copies
//! are proposals for a separate conditional command, never proof of delivery.
use super::{InvalidInput, field, identity, manifest, observations};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use ubeeq_runtime_contracts::identity::fingerprint;
mod gallery;
mod website;
pub use website::Website;
type Result<T> = std::result::Result<T, InvalidInput>;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Follow the requested Work revisions, including unpublished changes.
    Current,
    /// Count previously released copies only from active publication evidence.
    Baseline,
}
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub collection: &'a Value,
    pub native_provider: &'a str,
    pub native_destinations: &'a [String],
}
/// Supply unique Works in the requested order and the canonical copies
/// of those Works. The host resolves authorized external accounts even
/// when a single connection is shared between multiple Creators.
#[derive(Clone, Copy, Default)]
pub struct Inventory<'a> {
    pub works: &'a [&'a Value],
    pub publications: &'a [&'a Value],
    pub organization: &'a Value,
    pub accounts: &'a [&'a Value],
    pub remote_publications: &'a [&'a Value],
    pub forums: &'a [&'a Value],
    pub websites: &'a [Website<'a>],
}
#[derive(Debug, Default, PartialEq)]
pub struct Capture {
    pub requirements: Vec<Value>,
    /// Only identifiers. Creating a publication requires fresh authority
    /// and a conditional write by the host, followed by recapture.
    pub missing_native: Vec<Value>,
}
#[derive(Default)]
struct Selected {
    rows: BTreeMap<String, Value>,
    missing: BTreeMap<String, Value>,
}
impl Selected {
    fn add(&mut self, mut row: Value) -> Result<()> {
        let id = fingerprint(&json!([
            row["publicationId"],
            row["target"],
            row["contentRevision"],
            row["collectionRevision"],
            row["placementId"]
        ]));
        row["resultId"] = json!(id);
        if self
            .rows
            .insert(id, row.clone())
            .is_some_and(|old| old != row)
        {
            return Err(InvalidInput);
        }
        Ok(())
    }
    fn finish(self) -> Result<Capture> {
        let mut checked = manifest::Requirements::default();
        for row in self.rows.values() {
            checked.check(row).map_err(|_| InvalidInput)?;
        }
        Ok(Capture {
            requirements: self.rows.into_values().collect(),
            missing_native: self.missing.into_values().collect(),
        })
    }
}
fn items<'a>(v: &'a Value, k: &str) -> Result<&'a [Value]> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        _ => Err(InvalidInput),
    }
}
pub(super) fn revision(v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(identity(s)?.into()),
        _ => v
            .as_u64()
            .filter(|n| *n <= 9_007_199_254_740_991)
            .map(|n| n.to_string())
            .ok_or(InvalidInput),
    }
}
fn local_revision(v: Option<&Value>) -> Result<String> {
    match v.map(|p| &p["sync"]["localRevision"]) {
        None | Some(Value::Null) => Ok("unknown".into()),
        Some(n) => revision(n),
    }
}

type Publications<'a> = HashMap<&'a str, Vec<&'a Value>>;
impl Scope<'_> {
    fn scoped(&self, v: &Value) -> bool {
        v["tenantId"] == self.tenant && v["creatorId"] == self.creator
    }
    pub fn capture(&self, mode: Mode, data: Inventory<'_>) -> Result<Capture> {
        identity(self.tenant)?;
        identity(self.creator)?;
        identity(self.native_provider)?;
        let collection = field(self.collection, "collectionId")?;
        if !self.scoped(self.collection)
            || self.collection["status"] == "deleted"
            || data
                .organization
                .get("tenantId")
                .is_some_and(|id| id != self.tenant)
            || data
                .organization
                .get("creatorId")
                .is_some_and(|id| id != self.creator)
        {
            return Err(InvalidInput);
        }
        let mut ids = HashSet::new();
        for w in data.works {
            if !self.scoped(w) || !ids.insert(field(w, "workId")?) {
                return Err(InvalidInput);
            }
        }
        let mut publications = Publications::new();
        let mut copies = HashSet::new();
        for p in data.publications {
            let work = field(p, "workId")?;
            if !ids.contains(work) || !self.scoped(p) || !copies.insert(field(p, "publicationId")?)
            {
                return Err(InvalidInput);
            }
            publications.entry(work).or_default().push(*p);
        }
        let mut result = Selected::default();
        for p in items(data.organization, "publications")? {
            if p["collectionId"] == collection
                && p["destination"] == self.native_provider
                && matches!(p["release"].as_str(), Some("published" | "scheduled"))
            {
                self.native(&mut result, p, mode, data.works, &publications)?;
            }
        }
        self.galleries(&mut result, mode, &data, &publications)?;
        self.websites(&mut result, mode, &data)?;
        self.forums(&mut result, &data)?;
        result.finish()
    }

    fn native(
        &self,
        out: &mut Selected,
        p: &Value,
        mode: Mode,
        works: &[&Value],
        publications: &Publications<'_>,
    ) -> Result<()> {
        let collection = field(self.collection, "collectionId")?;
        let released = items(p, "releasedWorkIds")?
            .iter()
            .map(|id| id.as_str().ok_or(InvalidInput))
            .collect::<Result<HashSet<_>>>()?;
        let selected = items(p, "selectedWorkIds")?
            .iter()
            .map(|id| id.as_str().ok_or(InvalidInput))
            .collect::<Result<HashSet<_>>>()?;
        for w in works {
            let id = field(w, "workId")?;
            if !released.contains(id) || (p["scope"] == "selected" && !selected.contains(id)) {
                continue;
            }
            let candidates = publications
                .get(id)
                .into_iter()
                .flatten()
                .copied()
                .filter(|v| {
                    self.native_destinations
                        .iter()
                        .any(|name| v["destination"] == *name)
                })
                .collect::<Vec<_>>();
            let only = match &candidates[..] {
                [one] => Some(*one),
                _ => None,
            };
            if mode == Mode::Baseline && only.is_none_or(|v| v["status"] != "live") {
                continue;
            }
            let publication = match &candidates[..] {
                [] => {
                    let key = format!("native-release-{}", fingerprint(&json!([self.tenant, id])));
                    out.missing
                        .insert(id.to_owned(), json!({"workId":id,"publicationId":key}));
                    key
                }
                [one] => field(one, "publicationId")?.into(),
                _ => format!("ambiguous:{id}"),
            };
            let content = if mode == Mode::Baseline {
                local_revision(only)?
            } else {
                revision(&w["revision"])?
            };
            out.add(json!({"publicationId":publication,"workId":id,"contentRevision":content,"collectionRevision":revision(&p["revision"])?,
                "target":{"provider":self.native_provider,"connectionId":format!("native:{}",self.creator),"accountId":self.creator,"targetId":collection,"postType":"collection"},
                "placementId":collection,"audience":field(p,"audience")?,"kind":"native","required":true}))?;
        }
        Ok(())
    }

    fn forums(&self, out: &mut Selected, data: &Inventory<'_>) -> Result<()> {
        let c = self.collection;
        let collection = field(c, "collectionId")?;
        for link in items(c, "discordConnections")? {
            let id = field(link, "destinationId")?;
            let mut choices = data
                .forums
                .iter()
                .filter(|d| d["communityDestinationId"] == id);
            let Some(d) = choices.next() else { continue };
            if choices.next().is_some() || d.get("tenantId").is_some_and(|t| t != self.tenant) {
                return Err(InvalidInput);
            }
            if d["provider"] != "discord"
                || d["creatorIdentityId"] != self.creator
                || d["channelType"] != 15
            {
                continue;
            }
            let fallback = |key: &str| {
                if d[key].is_null() {
                    &d["communityInstallationId"]
                } else {
                    &d[key]
                }
            };
            let target = json!({"provider":"discord","accountId":fallback("remoteGuildId"),"connectionId":fallback("discordBotConnectionId"),"targetId":d["remoteChannelId"],"postType":"forum"});
            let metadata = ["metadataRevision", "revision"]
                .iter()
                .map(|k| &c[*k])
                .find(|v| !v.is_null())
                .map(revision)
                .transpose()?
                .unwrap_or_else(|| "0".into());
            for work in data.works {
                let work_id = field(work, "workId")?;
                out.add(json!({"publicationId":format!("discord-collection:{collection}:{id}:{work_id}"),
                    "workId":work_id,"target":target,"contentRevision":revision(&work["revision"])?,"collectionRevision":metadata,
                    "placementId":collection,"audience":"community","required":false,"kind":"collection_forum"}))?;
            }
        }
        Ok(())
    }
}
