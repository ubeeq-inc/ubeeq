//! Original queue-intent repair before terminal physical/financial recovery.
//! This does not render, authenticate an actor or grant Native accepting scope.
use crate::{
    Artifacts, Namespace, Options, ProcessingPolicy, Quota, Recovery, Result, Store, Transaction,
    terminal, text, truthy,
};
use serde_json::{Value, json};
use std::future::Future;
pub trait JobQueue {
    fn enqueue(&self, input: &Value) -> impl Future<Output = Result<Value>>;
    fn get(&self, id: &str) -> impl Future<Output = Result<Option<Value>>>;
}
/// Actual server configuration chooses queue type/retry policy and interruption
/// codes. These policies are not a request-supplied execution capability.
pub trait Policy {
    fn enqueue_request(&self, job: &Value) -> Result<Value>;
    fn validate_queue(&self, queue: Option<&Value>) -> Result<()>;
    fn interrupted_error(&self, job: &Value) -> String;
}
pub fn close_for_terminal(job: &Value, at: &str) -> Value {
    let mut next = job.clone();
    if matches!(
        job["artifactWrite"]["phase"].as_str(),
        Some("prepared" | "issued")
    ) {
        next["artifactWrite"]["phase"] = json!("closing");
        next["artifactWrite"]["closingAt"] = json!(at);
    }
    next
}
impl<S: Store, Q: Quota, A: Artifacts, P: ProcessingPolicy> Recovery<'_, S, Q, A, P> {
    pub async fn enqueue_intent<J: JobQueue, Policy: self::Policy>(
        &self,
        queue: &J,
        policy: &Policy,
        job: &Value,
    ) -> Result<()> {
        if terminal(job) || truthy(&job["queueId"]) {
            return Ok(());
        }
        let created = queue.enqueue(&policy.enqueue_request(job)?).await?;
        let creator = text(job, "creatorId")?;
        let id = text(job, "id")?;
        let mut tx = self.store.begin().await?;
        if let Some(row) = tx.read(Namespace::Jobs, creator, id).await?
            && !terminal(&row.value)
            && !truthy(&row.value["queueId"])
        {
            let mut next = row.value;
            next["queueId"] = created["id"].clone();
            tx.write(Namespace::Jobs, creator, id, next, row.revision)
                .await?;
        }
        tx.commit().await
    }
    /// Repair complete queue intents/outcomes, then deliver durable physical and
    /// financial settlements. Hosts with an authoring repair hook must invoke
    /// that actual hook after this succeeds, matching their configured lifecycle.
    pub async fn repair_queue<J: JobQueue, Policy: self::Policy, C: Fn() -> String>(
        &self,
        queue: &J,
        policy: &Policy,
        clock: C,
        best_effort: bool,
    ) -> Result<()> {
        for row in self.store.list(Namespace::Jobs).await? {
            let job = &row.value;
            if terminal(job) {
                continue;
            }
            let result = async {
                if !truthy(&job["queueId"]) {
                    return self.enqueue_intent(queue, policy, job).await;
                }
                let queued = queue.get(text(job, "queueId")?).await?;
                policy.validate_queue(queued.as_ref())?;
                let queued = queued.as_ref().ok_or_else(|| {
                    crate::Error::external("The original Creator queue requires reconciliation.")
                })?;
                let exhausted = queued["attempt"]
                    .as_f64()
                    .zip(queued["maxAttempts"].as_f64())
                    .is_some_and(|(a, m)| a >= m);
                if matches!(
                    queued["state"].as_str(),
                    Some("dead_lettered" | "cancelled" | "completed")
                ) || ubeeq_durable_jobs::expired_lease_at(queued, &clock())
                    && (exhausted || truthy(&job["providerStartedAt"]))
                {
                    let creator = text(job, "creatorId")?;
                    let id = text(job, "id")?;
                    let mut tx = self.store.begin().await?;
                    if let Some(current) = tx.read(Namespace::Jobs, creator, id).await?
                        && !terminal(&current.value)
                    {
                        let mut next = current.value;
                        next["state"] = json!("failed");
                        next["errorCode"] = json!(policy.interrupted_error(job));
                        next["updatedAt"] = json!(clock());
                        next.as_object_mut()
                            .ok_or_else(|| {
                                crate::Error::external(
                                    "The original Creator job requires reconciliation.",
                                )
                            })?
                            .remove("execution");
                        next = close_for_terminal(&next, &clock());
                        tx.write(Namespace::Jobs, creator, id, next, current.revision)
                            .await?;
                        tx.audit(
                            creator,
                            text(job, "actorId")?,
                            "creator-tool-job-failed",
                            id,
                        )
                        .await?;
                    }
                    tx.commit().await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                if !best_effort {
                    return Err(error);
                }
                self.defer(job, &error).await?;
            }
        }
        self.drain(Options {
            only: None,
            best_effort,
        })
        .await
    }
}
