//! Local publishing choices inherited from collection memberships.
//! Scope, eligibility and the list of allowed native destinations come
//! from the host. These helpers never dispatch or alter a remote post.
use super::{Error, Result, Scope, Value, json, key};
use std::collections::{BTreeSet, HashMap, HashSet};

mod stage;
pub use stage::{ApplyMode, GalleryChoice, GalleryResult, Stage};

const GALLERIES: &str = "galleryExternalCollectionIds";

fn pair(row: &Value) -> Result<(&str, Option<&str>)> {
    let account = match row.get("integrationAccountId") {
        None => None,
        Some(_) => Some(key(row, "integrationAccountId")?),
    };
    Ok((key(row, "destination")?, account))
}

fn same(left: &Value, right: &Value) -> bool {
    left["destination"] == right["destination"]
        && left.get("integrationAccountId") == right.get("integrationAccountId")
}

fn list<'a>(row: &'a Value, field: &str) -> Result<&'a [Value]> {
    match row.get(field) {
        None => Ok(&[]),
        Some(v) => v.as_array().map(Vec::as_slice).ok_or(Error::InvalidRecord),
    }
}
fn galleries(row: &Value) -> Result<&[Value]> {
    let ids = list(row, GALLERIES)?;
    if ids.iter().any(|id| id.as_str().is_none_or(str::is_empty)) {
        return Err(Error::InvalidRecord);
    }
    Ok(ids)
}
fn covered(intents: &[Value], publication: &Value) -> bool {
    intents.iter().any(|i| {
        i["publicationId"] == publication["publicationId"]
            || i["publicationId"].is_null() && same(i, publication)
    })
}
fn projection(row: &Value, fields: &[&str]) -> Value {
    let mut result = json!({});
    for field in fields {
        if let Some(v) = row.get(field) {
            result[*field] = v.clone();
        }
    }
    result
}
fn merge_galleries(first: &Value, second: &Value) -> Result<Value> {
    let mut result = Vec::new();
    for id in galleries(first)?.iter().chain(galleries(second)?) {
        if !result.contains(id) {
            result.push(id.clone());
        }
    }
    Ok(Value::Array(result))
}

/// A review binds a complete, authorized publication inventory to one Work.
/// Disabled rows also count when deciding whether a live post was deselected.
pub struct Review<'a> {
    work: &'a Value,
    publications: &'a [Value],
    intents: &'a [Value],
}

impl Scope<'_> {
    pub fn publishing<'a>(
        &self,
        work: &'a Value,
        publications: &'a [Value],
        intents: &'a [Value],
    ) -> Result<Review<'a>> {
        let id = key(work, "workId")?;
        if !self.owns(work) {
            return Err(Error::Denied);
        }
        let mut copies = HashMap::new();
        for row in publications.iter().chain(intents) {
            if !self.owns(row) || row["workId"] != id || !row["contentRestoreId"].is_null() {
                return Err(Error::Denied);
            }
            pair(row)?;
        }
        for row in publications {
            let publication = key(row, "publicationId")?;
            if copies.insert(publication, row).is_some() {
                return Err(Error::InvalidRecord);
            }
            key(row, "status")?;
        }
        let mut seen = HashSet::new();
        for row in intents {
            if !seen.insert(key(row, "publicationIntentId")?) || !row["enabled"].is_boolean() {
                return Err(Error::InvalidRecord);
            }
            if row.get("publicationId").is_some()
                && let Some(p) = copies.get(key(row, "publicationId")?)
                && !same(p, row)
            {
                return Err(Error::Denied);
            }
            galleries(row)?;
        }
        if !work["contentRestoreId"].is_null() {
            return Err(Error::Denied);
        }
        Ok(Review {
            work,
            publications,
            intents,
        })
    }

    /// Supply the joined collection profiles and their membership proofs in
    /// display order. These are direct memberships, never Volume expansion.
    pub fn required_destinations<'a>(
        &self,
        work: &Value,
        state: &Value,
        native: &str,
        members: impl IntoIterator<Item = (&'a Value, &'a Value)>,
    ) -> Result<Vec<Value>> {
        if native.trim().is_empty()
            || matches!(native, "website" | "deviantart")
            || !state.is_object()
        {
            return Err(Error::InvalidRecord);
        }
        if !self.owns(work)
            || state.get("tenantId").is_some_and(|id| id != self.tenant)
            || state.get("creatorId").is_some_and(|id| id != self.creator)
        {
            return Err(Error::Denied);
        }
        let mappings = state["mappings"].as_array().ok_or(Error::InvalidRecord)?;
        let releases = state["publications"]
            .as_array()
            .ok_or(Error::InvalidRecord)?;
        let mut rows = vec![];
        let mut seen = HashSet::new();
        for (collection, link) in members {
            let id = key(collection, "collectionId")?;
            self.get(id, Some(collection))?;
            if !seen.insert(id) {
                return Err(Error::InvalidRecord);
            }
            if matches!(key(collection, "status")?, "deleted" | "archived")
                || collection["managementState"] == "archived"
            {
                continue;
            }
            self.member(collection, link, work)?;
            let title = key(collection, "title")?;
            let choice = |destination: &str| json!({"collectionId":id,"collectionTitle":title,"destination":destination,"desiredStatus":"live"});
            for m in mappings.iter().filter(|m| {
                m["collectionId"] == id && m["enabled"] == true && m["authority"] == "native"
            }) {
                let mut value = choice("deviantart");
                value["integrationAccountId"] = json!(key(m, "accountId")?);
                value[GALLERIES] = json!([key(m, "remoteGalleryId")?]);
                rows.push(value);
            }
            for publication in releases.iter().filter(|p| p["collectionId"] == id) {
                if key(publication, "release")? != "unpublished" {
                    rows.push(choice(native));
                }
            }
            for website in list(collection, "websiteConnections")? {
                let mut value = choice("website");
                value["integrationAccountId"] = json!(key(website, "destinationId")?);
                rows.push(value);
            }
        }
        Ok(rows)
    }
}

/// Merge requested and inherited choices. Keep the earliest status and
/// schedule, and union the gallery selection in its original order.
pub fn merge<'a>(choices: impl IntoIterator<Item = &'a Value>) -> Result<Vec<Value>> {
    let mut positions = HashMap::new();
    let mut result = vec![];
    for row in choices {
        let account = pair(row)?;
        if !matches!(key(row, "desiredStatus")?, "draft" | "live" | "scheduled") {
            return Err(Error::InvalidRecord);
        }
        let pos = *positions.entry(account).or_insert_with(|| {
            result.push(row.clone());
            result.len() - 1
        });
        if account.0 == "deviantart" {
            if account.1.is_none() {
                return Err(Error::InvalidRecord);
            }
            let dest = &mut result[pos];
            dest[GALLERIES] = merge_galleries(dest, row)?;
            dest["galleryFeature"] =
                json!(dest["galleryFeature"] == true || row["galleryFeature"] == true);
        }
    }
    Ok(result)
}

impl Review<'_> {
    /// Preserve the original order and last settings for each status.
    /// Supply required placements when exporting a preset. An inherited
    /// placement must not follow the preset onto another Work.
    pub fn capture(&self, without: &[Value]) -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        for row in self.intents.iter().filter(|row| row["enabled"] == true) {
            rows.push(projection(
                row,
                &[
                    "destination",
                    "integrationAccountId",
                    "desiredStatus",
                    "scheduledAt",
                    GALLERIES,
                    "galleryFeature",
                ],
            ));
        }
        for p in self.publications.iter().filter(|p| {
            matches!(p["status"].as_str(), Some("live" | "draft")) && !covered(self.intents, p)
        }) {
            let mut row = projection(p, &["destination", "integrationAccountId"]);
            row["desiredStatus"] = p["status"].clone();
            if p["destination"] == "deviantart" {
                row[GALLERIES] = p["providerData"]["externalCollectionIds"]
                    .as_array()
                    .map_or_else(|| json!([]), |ids| json!(ids));
            }
            rows.push(row);
        }
        let mut positions = HashMap::new();
        let mut result = Vec::new();
        for mut row in rows {
            let group = (
                row["destination"].clone(),
                row["integrationAccountId"].clone(),
                row["desiredStatus"].clone(),
            );
            let index = *positions.entry(group).or_insert_with(|| {
                result.push(json!({}));
                result.len() - 1
            });
            if row["destination"] == "deviantart" {
                row[GALLERIES] = merge_galleries(&result[index], &row)?;
            }
            result[index] = row;
        }
        let mut independent = Vec::new();
        for mut choice in result {
            let inherited: Vec<_> = without.iter().filter(|r| same(r, &choice)).collect();
            if !inherited.is_empty() {
                if choice["destination"] != "deviantart" {
                    continue;
                }
                let mut ids = galleries(&choice)?.to_vec();
                for r in inherited {
                    let held = galleries(r)?;
                    ids.retain(|id| !held.contains(id));
                }
                if ids.is_empty() {
                    continue;
                }
                choice[GALLERIES] = Value::Array(ids);
            }
            independent.push(choice);
        }
        Ok(independent)
    }

    /// Return the affected collection titles in display order. The host
    /// formats any policy message. When removing just one publication,
    /// supply its authorized legacy memberships as the final fallback.
    pub fn removal_conflicts(
        &self,
        required: &[Value],
        change: &Value,
        legacy: &[Value],
    ) -> Result<Vec<String>> {
        let (platform, account) = pair(change)?;
        let mut selected = None;
        if platform == "deviantart" && change.get("publicationId").is_some() {
            let id = key(change, "publicationId")?;
            let intent = self.intents.iter().find(|i| i["publicationId"] == id);
            let publication = self.publications.iter().find(|p| p["publicationId"] == id);
            let fallback = legacy.iter().find(|r| r["externalPublicationId"] == id);
            if intent.is_some_and(|i| !same(i, change))
                || publication.is_some_and(|p| !same(p, change))
                || fallback.is_some_and(|r| {
                    r["externalAccountId"].as_str() != account
                        || r["assetId"] != self.work["workId"]
                })
            {
                return Err(Error::Denied);
            }
            let saved = intent
                .and_then(|i| i.get(GALLERIES))
                .or_else(|| {
                    publication.and_then(|p| p["providerData"].get("externalCollectionIds"))
                })
                .or_else(|| fallback.and_then(|r| r.get("externalCollectionIds")));
            selected = Some(match saved {
                Some(x) => x.as_array().ok_or(Error::InvalidRecord)?.as_slice(),
                None => &[],
            });
        }
        let remove = list(change, "galleryRemoveIds")?;
        let keep = galleries(change)?;
        let mut titles = vec![];
        for r in required.iter().filter(|r| same(r, change)) {
            let ids = galleries(r)?;
            if selected.is_some_and(|have| !ids.iter().any(|id| have.contains(id))) {
                continue;
            }
            if change["enabled"] == false
                || ids.iter().any(|id| {
                    remove.contains(id) || change.get(GALLERIES).is_some() && !keep.contains(id)
                })
            {
                let title = key(r, "collectionTitle")?.to_owned();
                if !titles.contains(&title) {
                    titles.push(title);
                }
            }
        }
        Ok(titles)
    }
}
