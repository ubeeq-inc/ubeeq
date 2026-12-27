//! Reconcile a gallery against the active deployment. A current site draft,
//! a successful build or a queued deployment cannot confirm a public link.
use super::*;
use icu_normalizer::ComposingNormalizer;
use ubeeq_runtime_contracts::identity::fingerprint;
use url::Url;

/// Resolve all documents through the same authorized workspace. The host
/// checks current edit authority, site contributors, gallery selection and
/// target before reading private deployment records. The snapshot must be
/// the immutable value at the supplied reference.
pub struct Website<'a> {
    pub target: &'a Value,
    pub attempt: Option<&'a Value>,
    pub intent: Option<&'a Value>,
    pub plan: Option<&'a Value>,
    pub snapshot: Option<(&'a str, &'a Value)>,
}

fn one<'a>(
    list: &'a Value,
    field: &str,
    mut matches: impl FnMut(&Value) -> bool,
) -> Result<Option<&'a Value>> {
    let Some(array) = list.get(field) else {
        return Ok(None);
    };
    let mut found = array
        .as_array()
        .ok_or(InvalidInput)?
        .iter()
        .filter(|v| matches(v));
    let first = found.next();
    if found.next().is_some() {
        return Err(InvalidInput);
    }
    Ok(first)
}

fn slug(row: &Value) -> Option<String> {
    let name = ComposingNormalizer::new_nfc()
        .normalize(row["slug"].as_str()?)
        .to_lowercase();
    if !name.starts_with(char::is_alphanumeric)
        || name
            .chars()
            .any(|c| !c.is_alphanumeric() && !matches!(c, '-' | '_'))
        || matches!(
            name.as_str(),
            "con" | "prn" | "aux" | "nul" | "com1" | "lpt1"
        )
    {
        return None;
    }
    Some(name)
}

fn gallery_url(target: &Value, site: &Value, gallery: &Value) -> Option<String> {
    let base = target["publicUrl"].as_str()?;
    if !durable_url(base) {
        return None;
    }
    let mut url = Url::parse(base).ok()?;
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let mut path = url.path_segments_mut().ok()?;
    path.pop_if_empty().push("galleries").push("collections");
    if let Some(id) = gallery["parentId"].as_str().filter(|id| !id.is_empty()) {
        let parent = one(site, "namedGalleries", |g| g["id"] == id).ok()??;
        path.push(&slug(parent)?);
    }
    path.push(&slug(gallery)?).push("");
    drop(path);
    Some(url.into())
}

impl<'a> Website<'a> {
    /// Resolve a snapshot only through the selected target's active attempt.
    pub(crate) fn linked_snapshot(&self) -> Result<(String, &'a Value)> {
        let Self {
            target,
            attempt,
            intent,
            plan,
            snapshot,
        } = *self;
        let active = field(target, "activeAttemptId")?;
        let account = field(target, "accountId")?;
        let owner = field(target, "workspaceId")?;
        let website = field(target, "websiteId")?;
        let target_id = field(target, "id")?;
        if let Some(a) = attempt
            && (a["workspaceId"] != owner
                || a["id"] != active
                || a["targetId"] != target_id
                || a["accountId"] != account)
        {
            return Err(InvalidInput);
        }
        if let Some(i) = intent
            && (i["workspaceId"] != owner
                || i["websiteId"] != website
                || !attempt.is_some_and(|a| a["intentId"] == i["id"] && field(i, "id").is_ok())
                || !i["attemptIds"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|id| id == active)))
        {
            return Err(InvalidInput);
        }
        if let Some(p) = plan
            && (p["workspaceId"] != owner
                || p["websiteId"] != website
                || !intent.is_some_and(|i| i["planId"] == p["id"] && field(p, "id").is_ok())
                || !p["targets"].as_array().is_some_and(|v| {
                    v.iter()
                        .any(|t| t["id"] == target_id && t["accountId"] == account)
                }))
        {
            return Err(InvalidInput);
        }
        let key = plan
            .map(|p| field(p, "snapshotReference").map(str::to_owned))
            .transpose()?
            .unwrap_or_default();
        let value = if let Some((id, snapshot)) = snapshot {
            if key.is_empty() || id != key || !snapshot.is_object() {
                return Err(InvalidInput);
            }
            snapshot
        } else {
            &Value::Null
        };
        let site = &value["website"];
        if !site.is_null() && (site["workspaceId"] != owner || site["id"] != website) {
            return Err(InvalidInput);
        }

        Ok((key, value))
    }
}

impl Copy<'_> {
    /// A valid record can still describe a different revision, audience
    /// or account. Preserve those differences for the readiness evaluator.
    pub fn website(&self, publication: &Value, records: Website<'_>) -> Result<Value> {
        let r = self.expected;
        let Website {
            target,
            attempt,
            intent,
            ..
        } = records;
        let placement = field(r, "placementId")?;
        let target_id = field(&r["target"], "targetId")?;
        if r["kind"] != "website"
            || r["target"]["provider"] != "website"
            || r["target"]["postType"] != format!("gallery:{placement}")
        {
            return Err(InvalidInput);
        }
        self.publication(publication)?;
        let selection = &publication["providerData"]["websiteSelection"];
        let owner = field(selection, "ownerId")?;
        let website = field(selection, "websiteId")?;
        if selection["galleryId"] != placement
            || selection["targetId"] != target_id
            || target["workspaceId"] != owner
            || target["id"] != target_id
            || target["websiteId"] != website
        {
            return Err(InvalidInput);
        }
        if target["serving"] != "active" || target["activeAttemptId"].is_null() {
            return Ok(self.unconfirmed(Unconfirmed::Pending));
        }
        let account = field(target, "accountId")?;
        let connection = if target["connectionId"].is_null() {
            target_id
        } else {
            field(target, "connectionId")?
        };
        let mut row = self.base(if attempt.is_some_and(|a| a["state"] == "failed") {
            "failed"
        } else {
            "confirmed"
        });
        row["target"]["accountId"] = json!(account);
        row["target"]["connectionId"] = json!(connection);
        let reference = |v: Option<&Value>, k: &str| -> Result<String> {
            v.map(|r| field(r, k).map(str::to_owned))
                .transpose()
                .map(Option::unwrap_or_default)
        };
        let (key, value) = records.linked_snapshot()?;
        let site = &value["website"];
        let gallery = one(site, "namedGalleries", |g| g["id"] == placement)?;
        let content = one(value, "galleries", |g| {
            g["publicationId"] == r["publicationId"] && g["workId"] == r["workId"]
        })?;
        let rev = gallery.map(fingerprint).unwrap_or_default();
        let active_revision = content
            .map(|v| fingerprint(&json!([rev, r["publicationId"], v["revision"]])))
            .unwrap_or_default();
        row["contentRevision"] = json!(
            content
                .map(|c| revision(&c["revision"]))
                .transpose()?
                .unwrap_or_default()
        );
        row["collectionRevision"] = json!(rev);
        row["audience"] = json!(reference(gallery, "access")?);
        let verified = attempt.is_some_and(|a| {
            a["state"] == "published" && a["verification"]["publicConfirmed"] == true
        });
        let listed = gallery.is_some_and(|g| {
            g["publicationIds"]
                .as_array()
                .is_some_and(|v| v.contains(&r["publicationId"]))
        });
        let published_at = attempt
            .map(|a| field(a, "updatedAt"))
            .transpose()?
            .unwrap_or(self.now);
        let id = reference(attempt, "id")?;
        row["evidence"] = json!({"kind":"website","reference":format!("website:{id}:{key}"),"publishedAt":published_at,
           "publicationLive":verified&&intent.is_some_and(|i|matches!(i["operation"].as_str(),Some("publish"|"rollback"))),
           "placementConfirmed":listed&&content.is_some(),"audienceAvailable":true,"activeDeploymentRevision":active_revision});
        optional_url(
            &mut row["evidence"],
            gallery
                .and_then(|g| gallery_url(target, site, g))
                .as_deref(),
        );
        Ok(row)
    }
}
