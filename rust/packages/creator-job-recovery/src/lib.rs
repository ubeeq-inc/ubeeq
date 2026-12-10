//! The original creator-job terminal recovery and settlement outbox. Physical
//! uncertainty never implies released capacity, absent bytes or refunded usage.
//! These factual repair operations do not grant actor or render authority.
use serde_json::{Value, json};
use std::future::Future;
use ubeeq_runtime_contracts::identity::fingerprint;
pub use ubeeq_runtime_contracts::{Error, Result};
pub mod execution;
pub mod queue_intents;
pub mod sources;

/// Server-owned processing-consumption policy. Byte evidence always comes from
/// the actual recovered artifact and the stored original job identity.
pub trait ProcessingPolicy {
    fn consume(&self, job: &Value, has_durable_output: bool) -> Result<bool>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Namespace {
    Jobs,
    Settlements,
    Audit,
}
impl Namespace {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jobs => "creator-tool-job",
            Self::Settlements => "creator-tool-settlement",
            Self::Audit => "audit",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Row {
    pub value: Value,
    pub revision: u64,
}
pub trait Transaction {
    fn read(
        &mut self,
        namespace: Namespace,
        creator: &str,
        id: &str,
    ) -> impl Future<Output = Result<Option<Row>>>;
    fn write(
        &mut self,
        namespace: Namespace,
        creator: &str,
        id: &str,
        value: Value,
        previous: u64,
    ) -> impl Future<Output = Result<()>>;
    fn audit(
        &mut self,
        creator: &str,
        actor: &str,
        action: &str,
        id: &str,
    ) -> impl Future<Output = Result<()>>;
    fn commit(self) -> impl Future<Output = Result<()>>;
}
pub trait Store {
    type Tx<'a>: Transaction
    where
        Self: 'a;
    fn begin(&self) -> impl Future<Output = Result<Self::Tx<'_>>>;
    fn list(&self, namespace: Namespace) -> impl Future<Output = Result<Vec<Row>>>;
    fn read(
        &self,
        namespace: Namespace,
        creator: &str,
        id: &str,
    ) -> impl Future<Output = Result<Option<Row>>>;
}
/// The real quota adapter must recover an earlier reservation by the SAME key,
/// including after admission is revoked; a denial is not absence evidence.
pub trait Quota {
    fn reserve(&self, input: Value) -> impl Future<Output = Result<Value>>;
    fn settle(&self, input: Value) -> impl Future<Output = Result<()>>;
}
pub trait Artifacts {
    fn recover(&self, job: &Value) -> impl Future<Output = Result<Option<Value>>>;
}
#[derive(Default)]
pub struct Options<'a> {
    pub only: Option<(&'a str, &'a str)>,
    pub best_effort: bool,
}
pub struct Recovery<'a, S, Q, A, P> {
    store: &'a S,
    quota: Q,
    artifacts: A,
    processing: P,
}
impl<'a, S: Store, Q: Quota, A: Artifacts, P: ProcessingPolicy> Recovery<'a, S, Q, A, P> {
    pub fn new(store: &'a S, quota: Q, artifacts: A, processing: P) -> Self {
        Self {
            store,
            quota,
            artifacts,
            processing,
        }
    }
    async fn defer(&self, job: &Value, error: &Error) -> Result<()> {
        let code = error.code.as_deref().unwrap_or("TOOL_RECOVERY_REQUIRED");
        let creator = text(job, "creatorId")?;
        let id = text(job, "id")?;
        let mut tx = self.store.begin().await?;
        let Some(row) = tx.read(Namespace::Jobs, creator, id).await? else {
            return tx.commit().await;
        };
        // A lost acknowledgement response is not a new failure after the
        // durable closure and its exact settlement have already been accepted.
        if row.value["reservationClosed"] == true
            && let Some(outbox) = tx.read(Namespace::Settlements, creator, id).await?
            && outbox.value["state"] == "settled"
            && outbox.value["input"]["creatorId"] == creator
            && outbox.value["input"]["idempotencyKey"] == id
        {
            return tx.commit().await;
        }
        if row.value["recoveryErrorCode"] == code {
            return tx.commit().await;
        }
        let actor = text(job, "actorId")?;
        let mut value = row.value;
        value["recoveryErrorCode"] = json!(code);
        tx.write(Namespace::Jobs, creator, id, value, row.revision)
            .await?;
        tx.audit(creator, actor, "creator-tool-recovery-deferred", id)
            .await?;
        tx.commit().await
    }
    async fn close_terminal(&self, job: &Value) -> Result<()> {
        let reservation = self.quota.reserve(job["reservation"].clone()).await?;
        let retained = self.artifacts.recover(job).await?;
        if !truthy(&reservation["allowed"]) {
            return if retained.is_some() {
                Err(unavailable(
                    "The retained artifact reservation requires reconciliation.",
                ))
            } else {
                Ok(())
            };
        }
        let creator = text(job, "creatorId")?;
        let id = text(job, "id")?;
        let mut tx = self.store.begin().await?;
        let Some(row) = tx.read(Namespace::Jobs, creator, id).await? else {
            return tx.commit().await;
        };
        if !terminal(&row.value)
            || row.value["state"] == "completed"
            || truthy(&row.value["reservationClosed"])
        {
            return tx.commit().await;
        }
        let write = row.value.get("artifactWrite").filter(|v| !v.is_null());
        let correct = match retained.as_ref() {
            Some(output) => write.is_some_and(|w| {
                w["phase"] == "completed"
                    && fingerprint(&w["object"]) == fingerprint(&output["storage"])
            }),
            None => write.is_none_or(|w| w["phase"] == "sealed"),
        };
        if !correct {
            return Err(unavailable(
                "The terminal artifact outcome needs reconciliation before quota settlement.",
            ));
        }
        let output = retained.as_ref().map(|r| &r["storage"]);
        let completed = self.processing.consume(&row.value, retained.is_some())?;
        let input = usage(&row.value, completed, output);
        let existing = tx.read(Namespace::Settlements, creator, id).await?;
        if let Some(old) = existing {
            if fingerprint(&old.value["input"]) != fingerprint(&input) {
                return Err(conflict());
            }
        } else {
            tx.write(
                Namespace::Settlements,
                creator,
                id,
                json!({"input":input,"state":"pending"}),
                0,
            )
            .await?;
        }
        let mut value = row.value;
        value["reservationClosed"] = json!(true);
        tx.write(Namespace::Jobs, creator, id, value, row.revision)
            .await?;
        tx.commit().await
    }
    async fn settle(&self, row: &Row) -> Result<()> {
        let input = &row.value["input"];
        let creator = text(input, "creatorId")?;
        let id = text(input, "idempotencyKey")?;
        self.quota.settle(input.clone()).await?;
        let mut tx = self.store.begin().await?;
        if let Some(current) = tx.read(Namespace::Settlements, creator, id).await?
            && current.value["state"] == "pending"
        {
            let mut value = current.value;
            value["state"] = json!("settled");
            tx.write(Namespace::Settlements, creator, id, value, current.revision)
                .await?;
        }
        if let Some(job) = tx.read(Namespace::Jobs, creator, id).await?
            && truthy(&job.value["recoveryErrorCode"])
        {
            let actor = text(&job.value, "actorId")?.to_owned();
            let mut value = job.value;
            value
                .as_object_mut()
                .ok_or_else(|| Error::external("Invalid creator-tool job."))?
                .remove("recoveryErrorCode");
            tx.write(Namespace::Jobs, creator, id, value, job.revision)
                .await?;
            tx.audit(creator, &actor, "creator-tool-recovery-completed", id)
                .await?;
        }
        tx.commit().await
    }
    /// Complete original two-pass outbox protocol. Re-read terminal state in
    /// the accepting transaction, then send durable settlement before its ack.
    pub async fn drain(&self, options: Options<'_>) -> Result<()> {
        let selected =
            |creator: &Value, id: &Value| options.only.is_none_or(|(c, i)| creator == c && id == i);
        for row in self.store.list(Namespace::Jobs).await? {
            let job = &row.value;
            if !selected(&job["creatorId"], &job["id"])
                || !terminal(job)
                || job["state"] == "completed"
                || !truthy(&job["reservationAttempted"])
                || truthy(&job["reservationClosed"])
            {
                continue;
            }
            if let Err(error) = self.close_terminal(job).await {
                if !options.best_effort {
                    return Err(error);
                }
                self.defer(job, &error).await?;
            }
        }
        for row in self.store.list(Namespace::Settlements).await? {
            let input = &row.value["input"];
            if row.value["state"] != "pending"
                || !selected(&input["creatorId"], &input["idempotencyKey"])
            {
                continue;
            }
            if let Err(error) = self.settle(&row).await {
                if !options.best_effort {
                    return Err(error);
                }
                let Some(job) = self
                    .store
                    .read(
                        Namespace::Jobs,
                        text(input, "creatorId")?,
                        text(input, "idempotencyKey")?,
                    )
                    .await?
                else {
                    return Err(error);
                };
                self.defer(&job.value, &error).await?;
            }
        }
        Ok(())
    }
}
fn terminal(job: &Value) -> bool {
    matches!(
        job["state"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| Error::external("The original creator-tool recovery record is invalid."))
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn unavailable(message: &str) -> Error {
    Error {
        code: Some("TOOL_UNAVAILABLE".into()),
        status: Some(503),
        message: message.into(),
    }
}
fn conflict() -> Error {
    Error {
        code: Some("REVISION_CONFLICT".into()),
        status: Some(409),
        message: "This resource changed. Refresh before continuing.".into(),
    }
}
fn usage(job: &Value, completed: bool, storage: Option<&Value>) -> Value {
    let credits = if completed {
        job["reservation"]
            .get("processingCreditsDelta")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(json!(0))
    } else {
        json!(0)
    };
    let mut input = json!({"creatorId":job["creatorId"],"operation":job["reservation"]["operation"],"idempotencyKey":job["id"],"processingCreditsUsed":credits,"storageBytesDelta":storage.map(|o|o["byteLength"].clone()).unwrap_or(json!(0))});
    if let Some(at) = storage.map(|o| &o["writtenAt"]).filter(|v| truthy(v)) {
        input["observedAt"] = at.clone();
    } else if completed {
        input["observedAt"] = job["updatedAt"].clone();
    }
    input
}
