//! Original durable Creator-job execution protocol. The host supplies its real
//! current authority, source/render ports and Native accepting scope. Neither
//! this constructor nor a recorded proof establishes configured-host readiness.
use crate::{
    Artifacts, Error, Namespace, Options, ProcessingPolicy, Quota, Recovery, Result, Store,
    Transaction, conflict, queue_intents, terminal, text, truthy, usage,
};
use serde_json::{Value, json};
use std::future::Future;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ubeeq_runtime_contracts::identity::fingerprint;

pub struct Output {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub metadata: Value,
}
pub trait ExecutionArtifacts: Artifacts {
    fn recover_execution(
        &self,
        job: &Value,
        token: &str,
    ) -> impl Future<Output = Result<Option<Value>>>;
    fn publish(
        &self,
        job: &Value,
        token: &str,
        bucket: &str,
        output: Output,
    ) -> impl Future<Output = Result<Value>>;
}
pub trait CurrentQuota: Quota {
    /// None means that the actual configured adapter has no admission method,
    /// matching the original optional port. An unavailable answer is not None.
    fn admission(&self, input: Value) -> impl Future<Output = Result<Option<Value>>>;
}
pub trait WorkerQueue: queue_intents::JobQueue {
    fn lease(&self, input: &Value) -> impl Future<Output = Result<Option<Value>>>;
    fn complete(&self, input: &Value) -> impl Future<Output = Result<()>>;
}
/// Product-specific current authority and rendering remain in the actual host.
/// Native transaction hooks MUST join the passed original transaction; they
/// cannot acknowledge a separate transaction or infer authority from job JSON.
pub trait Runtime<S: Store> {
    fn lease_request(&self, worker: &str) -> Value;
    fn active_actor(&self, actor: &str) -> impl Future<Output = Result<()>>;
    fn access<'t>(
        &self,
        job: &Value,
        transaction: Option<&mut S::Tx<'t>>,
    ) -> impl Future<Output = Result<()>>
    where
        S: 't;
    fn holds(&self, job: &Value) -> impl Future<Output = Result<()>>;
    fn native_transaction<'t>(
        &self,
        job: &Value,
        transaction: &mut S::Tx<'t>,
    ) -> impl Future<Output = Result<()>>
    where
        S: 't;
    fn saved_actor<F: Future<Output = Result<Value>>>(
        &self,
        job: &Value,
        operation: F,
    ) -> impl Future<Output = Result<Value>>;
    /// Execute the original availability/source-read/provider-dispatch path.
    /// This includes refreshing the active actor AFTER source I/O, before any
    /// inference or rendering. It must not consume a precomputed render receipt.
    fn render(&self, job: &Value) -> impl Future<Output = Result<Output>>;
    fn revalidate_images<'t>(
        &self,
        job: &Value,
        transaction: Option<&mut S::Tx<'t>>,
    ) -> impl Future<Output = Result<()>>
    where
        S: 't;
    /// The actual Native service owns monitoring, file custody, progress and
    /// publication. A host without that service must return unavailable.
    fn native_output(
        &self,
        job: &Value,
        token: &str,
        bucket: &str,
    ) -> impl Future<Output = Result<Value>>;
    fn native_import_accept<'t>(
        &self,
        job: &Value,
        transaction: &mut S::Tx<'t>,
    ) -> impl Future<Output = Result<()>>
    where
        S: 't;
    fn repair_native(&self) -> impl Future<Output = Result<()>>;
    fn after_native(&self, job: &Value) -> impl Future<Output = Result<()>>;
}
pub struct Worker<'a, 's, S, Q, A, P, J, H, R, C> {
    recovery: &'a Recovery<'s, S, Q, A, P>,
    queue: &'a J,
    queue_policy: &'a H,
    runtime: &'a R,
    bucket: &'a str,
    clock: C,
}
pub struct Configuration<'a> {
    pub artifact_bucket: &'a str,
}
impl<
    'a,
    's,
    S: Store,
    Q: CurrentQuota,
    A: ExecutionArtifacts,
    P: ProcessingPolicy,
    J: WorkerQueue,
    H: queue_intents::Policy,
    R: Runtime<S>,
    C: Fn() -> String,
> Worker<'a, 's, S, Q, A, P, J, H, R, C>
{
    pub fn new(
        recovery: &'a Recovery<'s, S, Q, A, P>,
        queue: &'a J,
        queue_policy: &'a H,
        runtime: &'a R,
        configuration: Configuration<'a>,
        clock: C,
    ) -> Result<Self> {
        if configuration.artifact_bucket.is_empty() {
            return Err(Error::external(
                "Creator-tool artifact storage is required.",
            ));
        }
        Ok(Self {
            recovery,
            queue,
            queue_policy,
            runtime,
            bucket: configuration.artifact_bucket,
            clock,
        })
    }
    async fn begin(&self, job: &Value) -> Result<S::Tx<'_>> {
        let mut tx = self.recovery.store.begin().await?;
        if native(job) {
            self.runtime.native_transaction(job, &mut tx).await?;
        }
        Ok(tx)
    }
    pub async fn run_next(&self, worker_id: &str) -> Result<Option<Value>> {
        self.recovery
            .repair_queue(self.queue, self.queue_policy, &self.clock, true)
            .await?;
        self.runtime.repair_native().await?;
        let Some(lease) = self
            .queue
            .lease(&self.runtime.lease_request(worker_id))
            .await?
        else {
            return Ok(None);
        };
        let payload = &lease["job"]["payload"];
        let creator = text(payload, "creatorId")?;
        let id = text(payload, "toolJobId")?;
        let job = self
            .recovery
            .store
            .read(Namespace::Jobs, creator, id)
            .await?;
        if job
            .as_ref()
            .is_none_or(|row| row.value["queueId"] != lease["job"]["id"] || terminal(&row.value))
        {
            self.queue.complete(&acknowledgement(&lease)).await?;
            return Ok(Some(
                json!({"jobId":id,"state":job.as_ref().map(|r|r.value["state"].clone()).unwrap_or(json!("missing"))}),
            ));
        }
        let job = job.unwrap().value;
        let operation = self.run_leased(job.clone(), &lease);
        let result = if native(&job) {
            self.runtime.saved_actor(&job, operation).await?
        } else {
            operation.await?
        };
        Ok(Some(result))
    }
    async fn run_leased(&self, initial: Value, lease: &Value) -> Result<Value> {
        let creator = text(&initial, "creatorId")?.to_owned();
        let id = text(&initial, "id")?.to_owned();
        let token = fingerprint(&lease["leaseToken"]);
        let mut job = initial;
        let processing = async {
            self.runtime.active_actor(text(&job, "actorId")?).await?;
            self.runtime.access(&job, None).await?;
            self.runtime.holds(&job).await?;
            let mut tx = self.begin(&job).await?;
            self.runtime.access(&job, Some(&mut tx)).await?;
            let row = tx.read(Namespace::Jobs, &creator, &id).await?.ok_or_else(conflict)?;
            if terminal(&row.value) { return Err(conflict()) }
            let mut next = row.value;
            next["state"] = json!("running");
            next["reservationAttempted"] = json!(true);
            next["attempt"] = lease["job"]["attempt"].clone();
            next["execution"] = json!({"token":token,"expiresAt":lease["job"]["leaseExpiresAt"]});
            next["updatedAt"] = json!((self.clock)());
            tx.write(Namespace::Jobs, &creator, &id, next.clone(), row.revision).await?;
            tx.commit().await?;
            job = next;
            let reservation = self.recovery.quota.reserve(job["reservation"].clone()).await?;
            if !truthy(&reservation["allowed"]) {
                return Err(coded(reservation["reasonCode"].as_str().unwrap_or("QUOTA_EXCEEDED"), 402, "Creator-tool quota is unavailable."));
            }
            if let Some(admission) = self.recovery.quota.admission(json!({"creatorId":creator,"operation":job["reservation"]["operation"],"idempotencyKey":job["reservation"]["idempotencyKey"]})).await?
                && admission["allowed"] != true {
                return Err(coded(admission["reasonCode"].as_str().unwrap_or("QUOTA_ADMISSION_DENIED"),402,"Creator-tool execution is no longer available."));
            }
            let mut artifact = self.recovery.artifacts.recover_execution(&job, &token).await?;
            if artifact.is_none() {
                if truthy(&job["providerStartedAt"]) {
                    return Err(coded("AI_PROVIDER_OUTCOME_UNKNOWN",409,"Review the interrupted provider attempt before another generation."));
                }
                let mut tx = self.begin(&job).await?;
                self.runtime.access(&job, Some(&mut tx)).await?;
                let row = tx.read(Namespace::Jobs, &creator, &id).await?;
                require_execution(row.as_ref().map(|r|&r.value), &token, &(self.clock)())?;
                if job["operation"] == "ai.polish" {
                    let row = row.unwrap();
                    let mut next = row.value;
                    next["providerStartedAt"] = json!((self.clock)());
                    tx.write(Namespace::Jobs, &creator, &id, next.clone(), row.revision).await?;
                    job = next;
                }
                tx.commit().await?;
                artifact = Some(if native(&job) {
                    self.runtime.native_output(&job, &token, self.bucket).await?
                } else {
                    let output = self.runtime.render(&job).await?;
                    self.runtime.active_actor(text(&job,"actorId")?).await?;
                    if job["operation"] == "image.transform" { self.runtime.revalidate_images(&job,None).await?; }
                    let limit = if job["operation"] == "ai.polish" { 256_000. } else { job["reservation"]["storageBytesDelta"].as_f64().unwrap_or(0.) };
                    if output.bytes.is_empty() || output.bytes.len() as f64 > limit {
                        return Err(coded("INVALID_TOOL_REQUEST",400,"The creator-tool output exceeds its reserved limit."));
                    }
                    self.recovery.artifacts.publish(&job, &token, self.bucket, output).await?
                });
            }
            let artifact = artifact.unwrap();
            self.runtime.holds(&job).await?;
            let mut tx = self.begin(&job).await?;
            self.runtime.access(&job, Some(&mut tx)).await?;
            let row = tx.read(Namespace::Jobs,&creator,&id).await?;
            require_execution(row.as_ref().map(|r|&r.value),&token,&(self.clock)())?;
            if job["operation"] == "image.transform" { self.runtime.revalidate_images(&job,Some(&mut tx)).await?; }
            let row = row.unwrap();
            let mut next = row.value;
            next["state"] = json!("completed");
            next["reservationClosed"] = json!(true);
            next["updatedAt"] = json!((self.clock)());
            let mut output = artifact.clone();
            remove(&mut output,"suggestion");
            next["output"] = output;
            for field in ["execution","pendingArtifact","nativeRendered"] { remove(&mut next,field); }
            tx.write(Namespace::Jobs,&creator,&id,next.clone(),row.revision).await?;
            if job["input"]["native"]["operation"] == "sequence.import" && truthy(&job["input"]["native"]["importSourceJobId"]) {
                self.runtime.native_import_accept(&job,&mut tx).await?;
            }
            let input = usage(&next,true,Some(&artifact["storage"]));
            if let Some(existing) = tx.read(Namespace::Settlements,&creator,&id).await? {
                if fingerprint(&existing.value["input"]) != fingerprint(&input) { return Err(conflict()) }
            } else {
                tx.write(Namespace::Settlements,&creator,&id,json!({"input":input,"state":"pending"}),0).await?;
            }
            tx.audit(&creator,text(&job,"actorId")?,"creator-tool-job-completed",&id).await?;
            tx.commit().await
        }.await;
        if let Err(error) = processing {
            // An unknown accepting response cannot be treated as a failed render.
            let current = self
                .recovery
                .store
                .read(Namespace::Jobs, &creator, &id)
                .await?;
            if current
                .as_ref()
                .is_none_or(|r| r.value["state"] != "completed")
            {
                let code = if error.status.is_some()
                    || error.code.as_deref() == Some("AI_PROVIDER_OUTCOME_UNKNOWN")
                {
                    error.code.as_deref().unwrap_or("TOOL_PROCESSING_FAILED")
                } else {
                    "TOOL_PROCESSING_FAILED"
                };
                self.finish_failure(&job, code, &token).await?;
            }
        }
        self.recovery
            .drain(Options {
                only: Some((&creator, &id)),
                best_effort: false,
            })
            .await?;
        let acknowledgement = acknowledgement(lease);
        if self
            .queue
            .get(text(&acknowledgement, "id")?)
            .await?
            .is_none_or(|q| q["state"] != "cancelled")
        {
            self.queue.complete(&acknowledgement).await?;
        }
        let current = self
            .recovery
            .store
            .read(Namespace::Jobs, &creator, &id)
            .await?
            .ok_or_else(|| Error::external("The original Creator job requires reconciliation."))?;
        if native(&current.value) && current.value["state"] == "completed" {
            self.runtime.after_native(&current.value).await?;
        }
        Ok(json!({"jobId":id,"state":current.value["state"]}))
    }
    async fn finish_failure(&self, job: &Value, code: &str, token: &str) -> Result<()> {
        let creator = text(job, "creatorId")?;
        let id = text(job, "id")?;
        // Failure is factual repair, not another render or actor authorization.
        let mut tx = self.recovery.store.begin().await?;
        let Some(row) = tx.read(Namespace::Jobs, creator, id).await? else {
            return tx.commit().await;
        };
        if terminal(&row.value)
            || truthy(&row.value["execution"])
                && row.value["execution"]["token"] != token
                && millis(&row.value["execution"]["expiresAt"])
                    .zip(millis(&json!((self.clock)())))
                    .is_some_and(|(expires, now)| expires > now)
        {
            return tx.commit().await;
        }
        let mut next = row.value;
        next["state"] = json!("failed");
        next["errorCode"] = json!(code);
        next["updatedAt"] = json!((self.clock)());
        remove(&mut next, "execution");
        next = queue_intents::close_for_terminal(&next, &(self.clock)());
        tx.write(Namespace::Jobs, creator, id, next, row.revision)
            .await?;
        tx.audit(
            creator,
            text(job, "actorId")?,
            "creator-tool-job-failed",
            id,
        )
        .await?;
        tx.commit().await
    }
}
fn native(job: &Value) -> bool {
    truthy(&job["input"]["native"])
}
fn acknowledgement(lease: &Value) -> Value {
    json!({"id":lease["job"]["id"],"leaseToken":lease["leaseToken"]})
}
fn remove(value: &mut Value, key: &str) {
    value.as_object_mut().unwrap().remove(key);
}
fn coded(code: &str, status: u16, message: &str) -> Error {
    Error {
        code: Some(code.into()),
        status: Some(status),
        message: message.into(),
    }
}
fn millis(value: &Value) -> Option<i128> {
    OffsetDateTime::parse(value.as_str()?, &Rfc3339)
        .ok()
        .map(|t| t.unix_timestamp_nanos().div_euclid(1_000_000))
}
fn require_execution(job: Option<&Value>, token: &str, now: &str) -> Result<()> {
    let job = job.ok_or_else(conflict)?;
    if job["state"] != "running"
        || job["execution"]["token"] != token
        || !millis(&job["execution"]["expiresAt"])
            .zip(millis(&json!(now)))
            .is_some_and(|(expires, now)| expires > now)
    {
        return Err(conflict());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn execution_requires_finite_live_original_ownership() {
        let at = "2026-12-10T12:00:00.000Z";
        let valid = json!({"state":"running","execution":{"token":"owner","expiresAt":"2026-12-10T12:00:01.000Z"}});
        assert!(require_execution(Some(&valid), "owner", at).is_ok());
        assert!(require_execution(None, "owner", at).is_err());
        assert!(require_execution(Some(&valid), "other", at).is_err());
        for expires in [
            json!(at),
            json!("2026-12-10T11:59:59.999Z"),
            json!("not-a-date"),
            Value::Null,
            json!({"expiresAt":"future"}),
        ] {
            let mut job = valid.clone();
            job["execution"]["expiresAt"] = expires;
            assert_eq!(
                require_execution(Some(&job), "owner", at)
                    .unwrap_err()
                    .code
                    .as_deref(),
                Some("REVISION_CONFLICT")
            );
        }
        for state in ["queued", "completed", "failed", "cancelled"] {
            let mut job = valid.clone();
            job["state"] = json!(state);
            assert!(require_execution(Some(&job), "owner", at).is_err());
        }
    }
}
