//! Pure write plans for a single publication. Each call runs inside the
//! host's transaction. Authorize from trusted context, condition every read
//! (including missing records), then atomically apply the complete plan.
//! A plan is neither a durable receipt nor permission to contact a provider.
use crate::{
    Error, configuration_revision, fingerprint, inherited_selection, is_identifier, safe_integer,
    validate_selection,
};
use serde_json::{Value, json};

mod configuration;
mod delivery;
pub use delivery::{DeliveryAction, DeliveryPlan, DeliveryTransaction, Review};
mod preparation;
pub use preparation::{Preparation, Target, copy_claim_keys};
#[cfg(test)]
mod tests;

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const NOT_FOUND: Failure = Failure::new("publication_not_found", "Publication not found.");
const INVALID_ID: Failure = Failure::new("invalid_request", "A stable request ID is required.");
const IDENTITY: &str = "publication_identity_conflict";
const RECONCILE: &str = "publication_reconciliation_required";
const REVISION: &str = "publication_revision_conflict";
const CONFLICT: &str = "idempotency_conflict";

/// Stable, input-independent failures for a host to project at its own boundary.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub message: &'static str,
}
impl Failure {
    pub const fn new(code: &'static str, message: &'static str) -> Self {
        Self { code, message }
    }
}
impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::InvalidRevision => Self::new(error.code(), "Invalid configuration revision."),
            Error::InvalidSelection => Self::new(error.code(), "Invalid image selection."),
            Error::NotFound => NOT_FOUND,
            Error::InvalidJson => Self::new(
                error.code(),
                "Image settings must contain finite JSON values.",
            ),
            _ => Self::new(error.code(), "Invalid publication image evidence."),
        }
    }
}

/// Scope from the authenticated host and its data routing decision.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub instance: &'a str,
    pub creator: &'a str,
    pub work: &'a str,
    pub publication: &'a str,
    pub home_cell: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Configure,
    Prepare,
    Adapt,
}

/// All lookups must be strongly consistent and guarded through commit.
/// An absent claim must have been checked in this transaction. An unreadable
/// record is an error. Bind policy checks to the initiating actor and scope.
pub trait Transaction: Sync {
    fn authorize(&self, subject: &Subject<'_>, action: Action) -> Result<(), Failure>;
    fn watermark(&self, input: &Value) -> Result<Value, Error>;
    fn validate_selection(
        &self,
        subject: &Subject<'_>,
        publication: &Value,
        selection: &Value,
    ) -> Result<(), Failure>;
    fn validate_legacy(
        &self,
        subject: &Subject<'_>,
    ) -> impl Future<Output = Result<(), Failure>> + Send;
    fn claim(&self, id: &str) -> impl Future<Output = Result<Option<Value>, Failure>> + Send;
    fn operation(&self, id: &str) -> impl Future<Output = Result<Option<Value>, Failure>> + Send;
}

/// Preconditions and writes for one command. A host assigns timestamps
/// and initial record revisions on create. Never overwrite claims or audits.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub work_revision: u64,
    pub publication_revision: u64,
    /// Full next record with an advanced revision, or None for a pure check.
    pub update: Option<Value>,
    pub claims: Vec<Value>,
    pub audit: Option<Value>,
    pub replayed: bool,
    /// The original revision on a replay, even after later changes.
    pub applied_revision: Option<u64>,
}

pub struct Subject<'a> {
    work: &'a Value,
    publication: &'a Value,
    scope: Scope<'a>,
    work_revision: u64,
    publication_revision: u64,
}

fn key(kind: &str, value: &Value) -> Result<String, Failure> {
    Ok(format!("{kind}-{}", fingerprint(value)?))
}
fn valid(s: &str) -> bool {
    is_identifier(&json!(s))
}
fn revision(value: &Value) -> Result<u64, Failure> {
    safe_integer(value).ok_or(Failure::new(
        REVISION,
        "A current record revision is required.",
    ))
}
fn assigned(record: &Value, field: &str) -> bool {
    record.get(field).is_some_and(|v| !v.is_null())
}

impl<'a> Subject<'a> {
    /// Accept server-loaded Work and managed Publication records only.
    pub fn new(scope: Scope<'a>, work: &'a Value, publication: &'a Value) -> Result<Self, Failure> {
        if ![
            scope.instance,
            scope.creator,
            scope.work,
            scope.publication,
            scope.home_cell,
        ]
        .into_iter()
        .all(valid)
            || work["id"] != scope.work
            || work["creatorId"] != scope.creator
            || work["instanceId"] != scope.instance
            || publication["id"] != scope.publication
            || publication["instanceId"] != scope.instance
            || publication["workId"] != scope.work
            || publication
                .get("creatorId")
                .is_some_and(|v| v != scope.creator)
            || work["homeCellId"] != scope.home_cell
            || publication["homeCellId"] != scope.home_cell
            || !is_identifier(&work["dataHomeRegion"])
            || work["dataHomeRegion"] != publication["dataHomeRegion"]
            || !is_identifier(&work["dataHomeAssignedAt"])
            || safe_integer(&work["routingRevision"]).is_none()
            || work["routingRevision"] != publication["routingRevision"]
        {
            return Err(NOT_FOUND);
        }
        Ok(Self {
            work,
            publication,
            scope,
            work_revision: revision(&work["revision"])?,
            publication_revision: revision(&publication["revision"])?,
        })
    }
    pub fn work(&self) -> &Value {
        self.work
    }
    pub fn publication(&self) -> &Value {
        self.publication
    }
    pub fn scope(&self) -> Scope<'a> {
        self.scope
    }
    fn identity(&self) -> Value {
        json!([self.scope.instance, self.scope.creator, self.scope.work])
    }
    fn request(&self, kind: &str, id: &str) -> Result<String, Failure> {
        if !valid(id) {
            return Err(INVALID_ID);
        }
        key(kind, &json!([self.scope.instance, self.scope.creator, id]))
    }
    fn authorize(&self, tx: &impl Transaction, action: Action) -> Result<(), Failure> {
        tx.authorize(self, action)?;
        self.available()
    }
    fn available(&self) -> Result<(), Failure> {
        if matches!(self.work["status"].as_str(), Some("archived" | "deleted")) {
            return Err(Failure::new(
                "publication_image_unavailable",
                "The source Work is unavailable.",
            ));
        }
        Ok(())
    }
    fn plan(&self, replayed: bool) -> Plan {
        Plan {
            work_revision: self.work_revision,
            publication_revision: self.publication_revision,
            update: None,
            claims: Vec::new(),
            audit: None,
            replayed,
            applied_revision: None,
        }
    }
    fn next(&self) -> Result<Value, Failure> {
        if self.publication_revision == MAX_REVISION {
            return Err(Failure::new(REVISION, "Publication revision is exhausted."));
        }
        let mut next = self.publication.clone();
        next["revision"] = json!(self.publication_revision + 1);
        Ok(next)
    }
    fn record(&self, id: &str) -> Value {
        let mut value = json!({"id":id,"instanceId":self.scope.instance});
        for name in [
            "homeCellId",
            "dataHomeRegion",
            "dataHomeAssignedAt",
            "routingRevision",
        ] {
            value[name] = self.work[name].clone();
        }
        value
    }
    fn claim(&self, id: &str, kind: &str, hash: &str) -> Value {
        let mut value = self.record(id);
        value["creatorId"] = json!(self.scope.creator);
        value["workId"] = json!(self.scope.work);
        value["publicationId"] = json!(self.scope.publication);
        value["kind"] = json!(kind);
        value["fingerprint"] = json!(hash);
        value
    }
    fn audit(&self, action: &str, payload: Value) -> Result<Value, Failure> {
        let id = key(
            "publication-audit",
            &json!([action, self.scope.instance, self.scope.publication, payload]),
        )?;
        let mut value = self.record(&id);
        value["action"] = json!(action);
        value["subjectId"] = json!(self.scope.publication);
        value["payload"] = payload;
        Ok(value)
    }
    fn owns(&self, claim: &Value, id: &str, kind: &str) -> bool {
        claim["id"] == id
            && claim["kind"] == kind
            && claim["instanceId"] == self.scope.instance
            && claim["creatorId"] == self.scope.creator
            && claim["workId"] == self.scope.work
            && claim["publicationId"] == self.scope.publication
            && claim["homeCellId"] == self.scope.home_cell
            && claim["dataHomeRegion"] == self.work["dataHomeRegion"]
    }
}
