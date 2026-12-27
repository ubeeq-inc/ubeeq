//! Project retained publication, job and gallery evidence for one authorized
//! Work. No operation here creates a job, retries a request or calls a provider.
use crate::{
    gallery::{self, Membership, Scope},
    metadata::{self, Observation},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod jobs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    WrongScope,
    InvalidRecord,
    AmbiguousIdentity,
}
type Result<T> = std::result::Result<T, Error>;
fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| gallery::valid(s))
        .ok_or(Error::InvalidRecord)
}
fn remove(row: &mut Value, key: &str) {
    if let Some(map) = row.as_object_mut() {
        map.remove(key);
    }
}
fn put(row: &mut Value, key: &str, value: Option<&Value>) {
    if let Some(v) = value {
        row[key] = v.clone()
    } else {
        remove(row, key)
    }
}

#[derive(Debug, PartialEq)]
pub struct Projection {
    /// Local row with derived status. Never persist it as the canonical copy.
    pub view: Value,
    /// Optional stale tag job repair, without any read-only fields. Recheck
    /// source revisions, account binding and job authority before committing.
    pub repair: Option<Value>,
}

/// A complete, already-authorized account journal for one Work. A missing
/// journal must never be substituted with an empty slice.
pub struct Journal<'a> {
    scope: Scope<'a>,
    jobs: BTreeMap<&'a str, &'a Value>,
    sequence: &'a [Value],
}
impl<'a> Journal<'a> {
    pub fn load(scope: Scope<'a>, jobs: &'a [Value]) -> Result<Self> {
        if ![scope.tenant, scope.creator, scope.work, scope.account]
            .into_iter()
            .all(gallery::valid)
        {
            return Err(Error::WrongScope);
        }
        let mut result = Self {
            scope,
            jobs: BTreeMap::new(),
            sequence: jobs,
        };
        for row in jobs {
            result.check_external(row)?;
            let key = text(&row["externalSyncJobId"])?;
            if result.jobs.insert(key, row).is_some() {
                return Err(Error::AmbiguousIdentity);
            }
        }
        Ok(result)
    }
    fn check_external(&self, row: &Value) -> Result<()> {
        self.scope
            .check_external(row)
            .map_err(|_| Error::WrongScope)?;
        if row
            .get("creatorId")
            .is_some_and(|v| v != self.scope.creator)
        {
            return Err(Error::WrongScope);
        }
        Ok(())
    }
    fn check(&self, row: &Value) -> Result<()> {
        self.scope.check_work(row).map_err(|_| Error::WrongScope)?;
        if row["integrationAccountId"] != self.scope.account || row["destination"] != "deviantart" {
            return Err(Error::WrongScope);
        }
        Ok(())
    }
    /// `legacy` is the matching historical copy if available. Pass resolved
    /// effective fields only when the Work has a saved field profile.
    pub fn project(
        &self,
        publication: &Value,
        desired: Option<&Value>,
        legacy: Option<&Value>,
        now: &str,
    ) -> Result<Projection> {
        self.check(publication)?;
        let uid = text(&publication["publicationId"])?;
        text(&publication["status"])?;
        text(&publication["sync"]["status"])?;
        if !publication["providerData"].is_null() && !publication["providerData"].is_object() {
            return Err(Error::InvalidRecord);
        }
        let mut result = self.job_view(publication, now)?;
        if let Some(record) = legacy {
            self.check_external(record)?;
            if record["externalPublicationId"] != uid || record["assetId"] != self.scope.work {
                return Err(Error::WrongScope);
            }
            observed(&mut result.view, desired, record)?;
        }
        Ok(result)
    }

    /// Only an unambiguous, sufficiently recent live observation can promote
    /// a draft intent. An explicit empty gallery selection stays empty.
    pub fn intent(&self, intent: &Value, publications: &[Value]) -> Result<Value> {
        self.check(intent)?;
        let mut matched = None;
        let mut ambiguous = false;
        for publication in publications {
            self.check(publication)?;
            let id = text(&publication["publicationId"])?;
            if intent
                .get("publicationId")
                .is_some_and(|wanted| wanted != id)
            {
                continue;
            }
            if matched.replace(publication).is_some() {
                ambiguous = true
            }
        }
        let mut view = intent.clone();
        let Some(p) = matched.filter(|_| !ambiguous) else {
            return Ok(view);
        };
        let data = &p["providerData"];
        let parse = |value: &Value| {
            ubeeq_ecmascript_date::parse(value.as_str()?, &ubeeq_ecmascript_date::Utc)
        };
        if intent["desiredStatus"] == "draft"
            && p["status"] == "live"
            && let (Some(checked), Some(updated)) = (
                parse(&data["lastPublicationStatusCheckedAt"]),
                parse(&intent["updatedAt"]),
            )
            && checked >= updated
        {
            view["desiredStatus"] = json!("live");
        }
        if intent["gallerySelectionEditedAt"].is_null()
            && intent["galleryExternalCollectionIds"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && let Some(ids) = data["externalCollectionIds"]
                .as_array()
                .filter(|ids| !ids.is_empty())
        {
            view["galleryExternalCollectionIds"] =
                json!(ids.iter().filter_map(Value::as_str).collect::<Vec<_>>());
            if data["feature"].is_boolean() {
                view["galleryFeature"] = data["feature"].clone()
            }
        }
        Ok(view)
    }
}

fn observed(publication: &mut Value, desired: Option<&Value>, record: &Value) -> Result<()> {
    let gallery = Membership::stored(record).map_err(|_| Error::InvalidRecord)?;
    let raw = &record["rawMetadataJson"];
    let saved = [
        &publication["sync"]["reconciliation"]["remote"]["description"],
        &record["externalDescription"],
    ]
    .into_iter()
    .find(|v| !v.is_null())
    .or_else(|| {
        [
            "description",
            "description_html",
            "artist_comments",
            "html",
            "excerpt",
        ]
        .iter()
        .map(|k| &raw[*k])
        .find(|v| v.is_string())
    })
    .filter(|v| v.is_string())
    .cloned();
    let observation = if let Some(profile) = desired {
        metadata::compare(publication, profile, Some(record)).map_err(|_| Error::InvalidRecord)?
    } else {
        Observation::Unknown
    };
    let clear = observation == Observation::Matches
        && publication["providerData"]["metadataReviewRequired"] == true
        && matches!(
            publication["sync"]["status"].as_str(),
            Some("local_newer" | "non_conflicting_changes")
        );
    if clear {
        publication["sync"]["status"] = json!("in_sync");
    }
    let data = &mut publication["providerData"];
    if observation != Observation::Unknown {
        data["metadataMatchesPublished"] = json!(observation == Observation::Matches);
    }
    if clear {
        data["metadataReviewRequired"] = json!(false);
        remove(data, "pendingDescriptionUpdate");
    }
    if !record["externalDraftId"].is_null() {
        data["externalDraftId"] = record["externalDraftId"].clone()
    }
    put(data, "observedDescription", saved.as_ref());
    data["descriptionObserved"] = json!(saved.is_some());
    data["externalCollectionIds"] = json!(gallery.ids);
    if let Some(featured) = gallery.featured {
        data["feature"] = json!(featured)
    }
    Ok(())
}
