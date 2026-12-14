//! Durable capture dispatch. The host owns the eligibility policy, provider
//! transport and atomic payment settlement. No network calls in transactions.
use super::*;
use member::Repository;
use time::{Duration, format_description::well_known::Rfc3339};

pub enum Observation<A> {
    Approved(A),
    Evidence(Vec<V>),
    AwaitingApproval,
    Unknown,
}

pub trait Host {
    type Approval<'a>;
    /// Check creator and offer policy before reading provider state.
    fn eligible(&mut self, order: &V, offer: &V) -> Result<()>;
    /// Read-only. Existing captures always take precedence over approval.
    fn observe<'a>(&mut self, order: &'a V) -> Observation<Self::Approval<'a>>;
    /// Use only the original captureRequestId. Return independently read
    /// evidence. Treat an ambiguous transport result as an error.
    fn capture(&mut self, approval: Self::Approval<'_>, order: &V) -> Result<Vec<V>>;
    /// Commit verified evidence and its effects in the job transaction.
    fn settle(
        &mut self,
        tx: &impl Transaction,
        order: &V,
        evidence: &[V],
        now: OffsetDateTime,
    ) -> Result<()>;
}

fn current(tx: &impl Transaction, job: &V, now: OffsetDateTime) -> Result<()> {
    if tx.get("job", string(&job["id"])?)?.as_ref() != Some(job)
        || OffsetDateTime::parse(string(&job["leaseUntil"])?, &Rfc3339)
            .map_err(|_| Error::InvalidRecord)?
            <= now
    {
        return Err(Error::StaleRevision);
    }
    Ok(())
}
fn snapshot(tx: &impl Transaction, job: &V, now: OffsetDateTime) -> Result<Option<(V, V)>> {
    current(tx, job, now)?;
    let id = string(&job["referenceId"])?;
    let order = tx.get("checkout", id)?.ok_or(Error::InvalidRecord)?;
    if !same(job, &order)
        || order["id"] != id
        || job["id"]
            != key(json!([
                "job",
                tx.deployment(),
                order["ownerId"],
                order["environment"],
                "capture",
                id
            ]))
    {
        return Err(Error::ForeignScope);
    }
    if matches!(order["state"].as_str(), Some("completed" | "failed")) {
        return Ok(None);
    }
    let version = string(&order["offerVersionId"])?;
    let offer = tx.get("offer", version)?.ok_or(Error::InvalidRecord)?;
    if !same(&order, &offer)
        || offer["id"] != version
        || order["connectionId"] != offer["connectionId"]
        || order["merchantId"] != offer["merchantId"]
    {
        return Err(Error::ForeignScope);
    }
    for field in [
        "connectionId",
        "merchantId",
        "providerOrderId",
        "captureRequestId",
        "reference",
        "currency",
        "customerId",
    ] {
        string(&order[field])?;
    }
    if !order["amountMinor"]
        .as_u64()
        .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
        || order["state"] != "pending"
        || !order["billing"].is_null()
        || !offer["billing"].is_null()
    {
        return Err(Error::InvalidRecord);
    }
    Ok(Some((order, offer)))
}

fn finish(tx: &impl Transaction, job: &V, now: OffsetDateTime, error: Option<&str>) -> Result<()> {
    current(tx, job, now)?;
    let mut row = job.clone();
    let fields = row.as_object_mut().ok_or(Error::InvalidRecord)?;
    fields.remove("leaseUntil");
    fields.remove("lastError");
    row["state"] = json!("done");
    if let Some(code) = error {
        let attempts = job["attempts"].as_u64().ok_or(Error::InvalidRecord)?;
        let delay = (1i64 << attempts.min(10)).min(900);
        row["dueAt"] = json!(stamp(
            now.checked_add(Duration::seconds(delay))
                .ok_or(Error::InvalidRecord)?
        )?);
        if code == "provider_order_not_approved" {
            row["state"] = json!("pending");
        } else {
            row["state"] = json!("failed");
            row["lastError"] = json!(code);
            let daily = key(json!([
                "delivery-alert",
                job["ownerId"],
                now.unix_timestamp().div_euclid(86400)
            ]));
            let notice = key(json!([
                "job",
                tx.deployment(),
                job["ownerId"],
                job["environment"],
                "creator_notice",
                daily
            ]));
            delivery::queue(
                tx,
                job,
                "creator_notice",
                string(&job["id"])?,
                &notice,
                &stamp(now)?,
            )?;
        }
    }
    tx.update("job", &row)
}

/// Process a single due capture. A durable intent authorizes only its first
/// send. After a crash or lost acknowledgement all later attempts are reads.
pub fn run_next(
    repo: &mut impl Repository,
    worker: &str,
    clock: impl Fn() -> OffsetDateTime,
    host: &mut impl Host,
) -> Result<Option<String>> {
    if worker.trim().is_empty() {
        return Err(Error::InvalidRecord);
    }
    let Some(job) =
        repo.transaction(|tx| delivery::claim(tx, worker, clock(), |j| j["kind"] == "capture"))?
    else {
        return Ok(None);
    };
    let mut process = || -> Result<()> {
        let Some((order, offer)) = repo.transaction(|tx| snapshot(tx, &job, clock()))? else {
            return repo.transaction(|tx| finish(tx, &job, clock(), None));
        };
        host.eligible(&order, &offer)?;
        let evidence = match host.observe(&order) {
            Observation::AwaitingApproval => {
                return repo.transaction(|tx| {
                    finish(tx, &job, clock(), Some("provider_order_not_approved"))
                });
            }
            Observation::Unknown => {
                return repo
                    .transaction(|tx| finish(tx, &job, clock(), Some("provider_outcome_unknown")));
            }
            Observation::Evidence(rows) => rows,
            Observation::Approved(approval) => {
                host.eligible(&order, &offer)?;
                let reserved = repo.transaction(|tx| {
                    let now = clock();
                    if snapshot(tx, &job, now)?
                        .as_ref()
                        .is_none_or(|(o, f)| o != &order || f != &offer)
                    {
                        return Err(Error::StaleRevision);
                    }
                    let id = key(json!(["capture.request", job["id"]]));
                    if tx.get("audit", &id)?.is_some() {
                        return Ok(false);
                    }
                    let record = extend(
                        base(&order, &id, &stamp(now)?),
                        json!({
                            "actorId": worker,
                            "action": "capture.request",
                            "resourceId": order["id"],
                            "reason": order["captureRequestId"]
                        }),
                    );
                    tx.insert("audit", &record, None)?;
                    Ok(true)
                })?;
                if !reserved {
                    return repo.transaction(|tx| {
                        finish(tx, &job, clock(), Some("provider_outcome_unknown"))
                    });
                }
                match host.capture(approval, &order) {
                    Ok(rows) => rows,
                    Err(_) => {
                        return repo.transaction(|tx| {
                            finish(tx, &job, clock(), Some("provider_outcome_unknown"))
                        });
                    }
                }
            }
        };
        if evidence.is_empty() {
            return repo
                .transaction(|tx| finish(tx, &job, clock(), Some("provider_outcome_unknown")));
        }
        repo.transaction(|tx| {
            let now = clock();
            if snapshot(tx, &job, now)?
                .as_ref()
                .is_none_or(|(o, f)| o != &order || f != &offer)
            {
                return Err(Error::StaleRevision);
            }
            host.settle(tx, &order, &evidence, now)?;
            finish(tx, &job, now, None)
        })
    };
    if let Err(error) = process() {
        repo.transaction(|tx| finish(tx, &job, clock(), Some("capture_failed")))?;
        return Err(error);
    }
    Ok(Some(string(&job["id"])?.to_owned()))
}
