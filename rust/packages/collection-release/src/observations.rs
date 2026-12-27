//! Build a release observation from authoritative records. The caller binds
//! the issuing cell, verifies the actor and all resource holds, and reads a
//! consistent snapshot. No request fields or remote response bodies belong
//! in the returned evidence.
use super::{InvalidInput, destination_key, field, identity, instant};
use serde_json::{Value, json};
use ubeeq_announcement_templates::durable_url;

mod destinations;
mod forum;
pub(super) mod gallery;
mod website;
pub use destinations::{Destination, Destinations};
pub use gallery::Gallery;
pub use website::Website;

type Result<T> = std::result::Result<T, InvalidInput>;

/// A failed lookup is different from a read that could not be completed.
/// Propagate storage errors before constructing an observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unconfirmed {
    Pending,
    Failed,
    Unknown,
    Unsupported,
}

#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub creator: &'a str,
    pub collection: &'a str,
    pub release: &'a str,
}

/// Scope and time are immutable throughout the observation of one copy.
pub struct Copy<'a> {
    scope: Scope<'a>,
    expected: &'a Value,
    now: &'a str,
}

/// The host resolves the effective ordered membership against current
/// visibility, publication policy and the release clock.
pub struct Placement<'a> {
    pub publication: &'a Value,
    pub included: bool,
    pub binding: &'a Value,
    pub url: Option<&'a str>,
}

fn revision(value: &Value) -> Result<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    if let Some(n) = value.as_u64().filter(|n| *n <= 9_007_199_254_740_991) {
        return Ok(n.to_string());
    }
    identity(value.as_str().ok_or(InvalidInput)?).map(str::to_owned)
}

fn optional_url(evidence: &mut Value, url: Option<&str>) {
    if let Some(url) = url.filter(|v| durable_url(v)) {
        evidence["durableUrl"] = json!(url)
    }
}

// The input can come from a richer connection record. Project only the
// five identifiers validated by destination_key.
fn public_target(source: &Value) -> Value {
    let mut result = json!({});
    for field in [
        "provider",
        "accountId",
        "connectionId",
        "targetId",
        "postType",
    ] {
        result[field] = source[field].clone();
    }
    result
}

fn live(publication: &Value) -> bool {
    publication["status"] == "live"
        && matches!(
            publication["visibility"].as_str(),
            Some("public" | "unlisted")
        )
}

impl<'a> Copy<'a> {
    /// Validate the frozen fields independently of any result. Pass the
    /// complete manifest to `evaluate` to catch collisions between copies.
    pub fn new(scope: Scope<'a>, expected: &'a Value, now: &'a str) -> Result<Self> {
        for key in [scope.tenant, scope.creator, scope.collection, scope.release] {
            identity(key)?;
        }
        instant(now).ok_or(InvalidInput)?;
        for name in [
            "resultId",
            "workId",
            "publicationId",
            "contentRevision",
            "collectionRevision",
            "placementId",
            "audience",
        ] {
            field(expected, name)?;
        }
        destination_key(&expected["target"])?;
        if !expected["required"].is_boolean() {
            return Err(InvalidInput);
        }
        match expected["kind"].as_str() {
            Some("native" | "external_gallery" | "collection_forum" | "adapter") => {}
            Some("website") => {
                field(expected, "deploymentRevision")?;
            }
            _ => return Err(InvalidInput),
        }
        Ok(Self {
            scope,
            expected,
            now,
        })
    }

    fn base(&self, state: &str) -> Value {
        let mut value = json!({"releaseId":self.scope.release,"observedAt":self.now,"state":state});
        value["target"] = public_target(&self.expected["target"]);
        for key in [
            "resultId",
            "workId",
            "publicationId",
            "contentRevision",
            "collectionRevision",
            "placementId",
            "audience",
        ] {
            value[key] = self.expected[key].clone();
        }
        value
    }

    pub fn unconfirmed(&self, state: Unconfirmed) -> Value {
        self.base(match state {
            Unconfirmed::Pending => "pending",
            Unconfirmed::Failed => "failed",
            Unconfirmed::Unknown => "unknown",
            Unconfirmed::Unsupported => "unsupported",
        })
    }

    fn owns(&self, row: &Value) -> bool {
        row["creatorId"] == self.scope.creator && row["tenantId"] == self.scope.tenant
    }
    fn publication(&self, row: &Value) -> Result<()> {
        if !self.owns(row)
            || row["publicationId"] != self.expected["publicationId"]
            || row["workId"] != self.expected["workId"]
        {
            return Err(InvalidInput);
        }
        Ok(())
    }
    fn work(&self, row: &Value) -> Result<()> {
        if !self.owns(row)
            || row["workId"] != self.expected["workId"]
            || matches!(row["status"].as_str(), Some("deleted" | "archived"))
        {
            return Err(InvalidInput);
        }
        Ok(())
    }

    /// The caller confirms that the Work and all sources remain available.
    /// Missing, stale or private publications have no confirming evidence.
    pub fn native_work(
        &self,
        work: &Value,
        publication: Option<&Value>,
        url: Option<&str>,
    ) -> Result<Value> {
        let r = self.expected;
        if r["kind"] != "native" || r["target"]["postType"] != "work" {
            return Err(InvalidInput);
        }
        self.work(work)?;
        let pending = || self.unconfirmed(Unconfirmed::Pending);
        let Some(p) = publication else {
            return Ok(pending());
        };
        self.publication(p)?;
        let version = &p["providerData"]["contentRepresentation"]["manifest"];
        let representation = if version["schemaVersion"] == 1 {
            Some(field(version, "id")?)
        } else {
            None
        };
        if !live(p)
            || revision(&work["revision"])? != r["contentRevision"]
            || revision(&p["sync"]["localRevision"])? != r["contentRevision"]
            || r.get("representationId")
                .is_some_and(|id| id.as_str() != representation || representation.is_none())
        {
            return Ok(pending());
        }
        let id = field(p, "publicationId")?;
        let reference = if let Some(v) = representation {
            v
        } else {
            field(p, "updatedAt")?
        };
        let published = if p["publishedAt"].is_null() {
            field(p, "updatedAt")?
        } else {
            field(p, "publishedAt")?
        };
        let mut row = self.base("confirmed");
        row["evidence"] = json!({"kind":"native","reference":format!("native:{id}:{reference}"),"publishedAt":published,
            "publicationLive":true,"placementConfirmed":true,"audienceAvailable":true});
        optional_url(&mut row["evidence"], url);
        Ok(row)
    }

    /// Preserve changed placements, revisions and audiences so the evaluator
    /// can distinguish a changed source from a pending publication.
    pub fn native_collection(
        &self,
        work: &Value,
        publication: &Value,
        placement: Placement<'_>,
    ) -> Result<Value> {
        let r = self.expected;
        let p = placement.publication;
        if r["kind"] != "native"
            || r["target"]["postType"] != "collection"
            || p["collectionId"] != self.scope.collection
            || p["destination"] != r["target"]["provider"]
            || p.get("creatorId").is_some_and(|v| v != self.scope.creator)
            || p.get("tenantId").is_some_and(|v| v != self.scope.tenant)
            || placement.binding["postType"] != "collection"
            || placement.binding["targetId"] != self.scope.collection
            || placement.binding["accountId"] != self.scope.creator
        {
            return Err(InvalidInput);
        }
        destination_key(placement.binding)?;
        self.work(work)?;
        self.publication(publication)?;
        let rev = revision(&p["revision"])?;
        if rev.is_empty() {
            return Err(InvalidInput);
        }
        let mut row = self.base(if publication["status"] == "failed" {
            "failed"
        } else {
            "confirmed"
        });
        row["contentRevision"] = json!(revision(&publication["sync"]["localRevision"])?);
        row["collectionRevision"] = json!(rev);
        row["target"] = public_target(placement.binding);
        row["audience"] = json!(field(p, "audience")?);
        let at = field(publication, "updatedAt")?;
        let id = field(publication, "publicationId")?;
        let now = instant(self.now).ok_or(InvalidInput)?;
        let when = p["scheduledAt"].as_str();
        let released = p["release"] == "published"
            || p["release"] == "scheduled" && when.and_then(instant).is_some_and(|v| v <= now);
        let published_at = publication["publishedAt"]
            .as_str()
            .or_else(|| publication["sync"]["lastSuccessfulAt"].as_str())
            .unwrap_or(self.now);
        row["evidence"] = json!({"kind":"native","reference":format!("native:{id}:{rev}:{at}"),"publishedAt":published_at,
            "publicationLive":live(publication)&&revision(&work["revision"])?==r["contentRevision"],
            "placementConfirmed":placement.included,"audienceAvailable":released&&p["audience"]!="private"});
        if let Some(value) = when {
            row["evidence"]["availableAt"] = json!(value)
        }
        optional_url(&mut row["evidence"], placement.url);
        Ok(row)
    }
}
