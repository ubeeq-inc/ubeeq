//! Dispatch one Core turn using the host's durable queue and scoped consumers.
//! Only fairness hints live here. A missed wakeup never changes job ownership.
use super::{
    Error, Notifications, ObservedLease, Queue, Result, Store, millis, text, timestamp, truthy,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repair {
    Upload,
    Output,
    Usage,
}

impl Repair {
    fn deferred(self) -> &'static str {
        match self {
            Self::Upload => "upload.queue_repair_deferred",
            Self::Output => "storage.output_repair_deferred",
            Self::Usage => "usage.settlement_retry_deferred",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Website {
    Deploy,
    Build,
}

/// Implementations must enforce current workspace, cell and actor authority.
/// Website writes must enlist the observed lease in their accepting transaction.
/// A retry must resume the original attempt, including any remote uncertainty.
#[allow(async_fn_in_trait)]
pub trait Host<S> {
    async fn preparation(&self, worker: &str) -> Result<Option<Value>>;
    async fn repair(&self, kind: Repair) -> Result<()>;
    async fn audit(&self, cell: &str, action: &'static str) -> Result<()>;
    async fn commerce(&self, worker: &str) -> Result<Option<Value>>;
    /// Apply current hold policy and recover the deployment outbox before leasing.
    async fn maintain_websites(&self) -> Result<()>;
    async fn execute_website(
        &self,
        kind: Website,
        workspace: &str,
        target: &str,
        lease: &ObservedLease<'_, S>,
    ) -> Result<Value>;
    async fn process_asset(&self, worker: &str) -> Result<Option<Value>>;
}

/// Bind these options once from trusted host settings, never from a wakeup.
pub struct Consumers {
    pub preparation: bool,
    pub commerce: bool,
    pub deployment: bool,
    pub build: bool,
    pub repairs: Vec<Repair>,
}

pub struct Dispatcher {
    cell: String,
    consumers: Consumers,
    preparation_first: AtomicBool,
    commerce_first: AtomicBool,
}

impl Dispatcher {
    pub fn new(cell: &str, consumers: Consumers) -> Result<Self> {
        if cell.is_empty() || cell.trim() != cell {
            return Err(Error::external("A worker cell is required."));
        }
        Ok(Self {
            cell: cell.into(),
            consumers,
            preparation_first: AtomicBool::new(true),
            commerce_first: AtomicBool::new(true),
        })
    }

    pub async fn run<S: Store, N: Notifications, C: Fn() -> String, T: Fn() -> String>(
        &self,
        queue: &Queue<S, N, C, T>,
        host: &impl Host<S>,
        worker: &str,
    ) -> Result<Option<Value>> {
        if worker.is_empty() || worker.trim() != worker {
            return Err(Error::external("A worker identity is required."));
        }
        if !self.consumers.preparation {
            return self.core(queue, host, worker).await;
        }
        let first = self.preparation_first.fetch_xor(true, Relaxed);
        let mut failure = None;
        for preparation in [first, !first] {
            let result = if preparation {
                host.preparation(worker).await
            } else {
                self.core(queue, host, worker).await
            };
            match result {
                Ok(Some(v)) if !v.is_null() => return Ok(Some(v)),
                Ok(_) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                    if preparation {
                        let _ = host
                            .audit(&self.cell, "content.preparation.worker_deferred")
                            .await;
                    }
                }
            }
        }
        failure.map_or(Ok(None), Err)
    }

    async fn core<S: Store, N: Notifications, C: Fn() -> String, T: Fn() -> String>(
        &self,
        queue: &Queue<S, N, C, T>,
        host: &impl Host<S>,
        worker: &str,
    ) -> Result<Option<Value>> {
        for kind in [Repair::Upload, Repair::Output, Repair::Usage] {
            if self.consumers.repairs.contains(&kind) && host.repair(kind).await.is_err() {
                host.audit(&self.cell, kind.deferred()).await?;
            }
        }
        if self.consumers.commerce
            && self.commerce_first.swap(false, Relaxed)
            && let Some(value) = host.commerce(worker).await?
            && truthy(&value)
        {
            return Ok(Some(value));
        }
        self.commerce_first.store(true, Relaxed);
        if self.consumers.deployment {
            host.maintain_websites().await?;
            if let Some(v) = queue
                .website(host, worker, &self.cell, Website::Deploy)
                .await?
            {
                return Ok(Some(v));
            }
        }
        if self.consumers.build
            && let Some(v) = queue
                .website(host, worker, &self.cell, Website::Build)
                .await?
        {
            return Ok(Some(v));
        }
        let result = host.process_asset(worker).await?;
        if self.consumers.commerce && result.as_ref().is_none_or(Value::is_null) {
            return host.commerce(worker).await;
        }
        Ok(result)
    }
}

impl<S: Store, N: Notifications, C: Fn() -> String, T: Fn() -> String> Queue<S, N, C, T> {
    async fn website(
        &self,
        host: &impl Host<S>,
        worker: &str,
        cell: &str,
        kind: Website,
    ) -> Result<Option<Value>> {
        let (name, target, field) = match kind {
            Website::Deploy => ("website.deploy", "attemptId", "attempt"),
            Website::Build => ("website.build", "buildId", "build"),
        };
        let Some(lease) = self
            .lease(
                &json!({"cellId":cell,"workerId":worker,"types":[name],"leaseDurationSeconds":120}),
            )
            .await?
        else {
            return Ok(None);
        };
        let job = &lease["job"];
        let mut receipt = json!({"id":job["id"],"leaseToken":lease["leaseToken"],"cellId":cell,"attempt":job["attempt"],"leaseExpiresAt":job["leaseExpiresAt"]});
        let current = self.capture_lease(&receipt).await?;
        let row = current
            .record_for(self.store())
            .ok_or_else(|| Error::external("Foreign job store."))?;
        if row["type"] != name || row["payload"] != job["payload"] || row["id"] != job["id"] {
            return Err(Error::external("Website job changed after claim."));
        }
        let outcome = async {
            let payload = &row["payload"];
            let workspace = text(payload, "workspaceId")?;
            let id = text(payload, target)?;
            if workspace.trim().is_empty() || id.trim().is_empty() {
                return Err(Error::external("Website job identity is incomplete."));
            }
            let result = host.execute_website(kind, workspace, id, &current).await?;
            if kind == Website::Deploy {
                match result["state"].as_str() {
                    Some("busy" | "unknown" | "verifying") => {
                        self.defer_website(
                            &mut receipt,
                            30_000,
                            "website_reconciliation_pending",
                            "Waiting for serving evidence or the prior writer.",
                        )
                        .await?;
                        return Ok(json!({(field):result}));
                    }
                    Some(
                        "queued" | "generating" | "uploading" | "activating" | "published"
                        | "unpublished" | "failed" | "reconnect_required" | "superseded"
                        | "cancelled",
                    ) => {}
                    _ => return Err(Error::external("Unrecognized deployment state.")),
                }
            }
            self.complete(&receipt).await?;
            Ok(json!({(field):result}))
        }
        .await;
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                let (delay, code, message) = match kind {
                    Website::Deploy => (
                        30_000,
                        "website_deployment_pending",
                        "Hosting deployment requires recovery.",
                    ),
                    Website::Build => (
                        1_000,
                        "website_worker_failed",
                        "Website worker could not complete this attempt.",
                    ),
                };
                self.defer_website(&mut receipt, delay, code, message)
                    .await?;
                Err(error)
            }
        }
    }

    async fn defer_website(
        &self,
        receipt: &mut Value,
        delay: i128,
        code: &str,
        message: &str,
    ) -> Result<()> {
        let now = millis(&self.now()).ok_or_else(|| Error::external("Invalid retry clock."))?;
        receipt["retryAt"] = json!(timestamp(now + delay)?);
        receipt["error"] = json!({"code":code,"message":message});
        self.retry(receipt).await
    }
}
