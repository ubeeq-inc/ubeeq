//! Durable, read-only provider checks for pending orders and recent payments.
use super::*;
use time::{Duration, format_description::well_known::Rfc3339};

/// Queue at most one check per pending order per quarter hour and one per
/// recent payment per UTC day. Existing windows do not consume the batch.
pub fn schedule(
    tx: &impl Transaction,
    now: OffsetDateTime,
    limit: usize,
    recent_days: u32,
) -> Result<usize> {
    let at = stamp(now)?;
    let cutoff = now
        .checked_sub(Duration::days(i64::from(recent_days)))
        .ok_or(Error::InvalidRecord)?;
    let mut count = 0;
    for kind in ["checkout", "payment"] {
        for row in tx.list(kind)? {
            if count >= limit {
                return Ok(count);
            }
            let id = string(&row["id"])?;
            if kind == "checkout" && row["state"] == "creating" {
                count += usize::from(creation::enqueue(tx, &row, &at)?);
                continue;
            }
            let window = if kind == "checkout" {
                if !(row["state"] == "pending"
                    || (!row["billing"].is_null()
                        && row["state"] == "completed"
                        && !matches!(
                            row["subscriptionState"].as_str(),
                            Some("CANCELLED" | "EXPIRED")
                        )))
                {
                    continue;
                }
                key(json!([
                    "pending-order",
                    id,
                    now.unix_timestamp().div_euclid(900)
                ]))
            } else {
                if !matches!(
                    row["state"].as_str(),
                    Some("completed" | "partially_refunded")
                ) || OffsetDateTime::parse(string(&row["createdAt"])?, &Rfc3339)
                    .map_err(|_| Error::InvalidRecord)?
                    <= cutoff
                {
                    continue;
                }
                key(json!([
                    "recent",
                    id,
                    now.unix_timestamp().div_euclid(86400)
                ]))
            };
            if row["deploymentId"] != tx.deployment() {
                return Err(Error::ForeignScope);
            }
            let job = key(json!([
                "job",
                tx.deployment(),
                row["ownerId"],
                row["environment"],
                "reconcile",
                window
            ]));
            if tx.get("job", &job)?.is_some() {
                continue;
            }
            delivery::queue(tx, &row, "reconcile", id, &job, &at)?;
            count += 1;
        }
    }
    Ok(count)
}

pub struct Check {
    job: V,
    source: V,
    kind: &'static str,
}
pub fn claim(tx: &impl Transaction, worker: &str, now: OffsetDateTime) -> Result<Option<Check>> {
    if worker.is_empty() {
        return Err(Error::InvalidRecord);
    }
    let Some(job) = delivery::claim(tx, worker, now, |j| j["kind"] == "reconcile")? else {
        return Ok(None);
    };
    let id = string(&job["referenceId"])?;
    let (kind, source) = match (tx.get("checkout", id)?, tx.get("payment", id)?) {
        (Some(row), None) => ("checkout", row),
        (None, Some(row)) => ("payment", row),
        _ => {
            delivery::finish(tx, &job, now, Some("reconciliation_source_missing"))?;
            return Ok(None);
        }
    };
    if source["id"] != id || !same(&job, &source) {
        return Err(Error::ForeignScope);
    }
    Ok(Some(Check { job, kind, source }))
}

impl Check {
    pub fn id(&self) -> &str {
        self.job["id"].as_str().unwrap()
    }
    pub fn source(&self) -> &V {
        &self.source
    }
    pub fn is_payment(&self) -> bool {
        self.kind == "payment"
    }
    pub fn matches(&self, app: &V) -> bool {
        same(&self.source, app)
            && self.source["connectionId"] == app["id"]
            && app["state"] != "disconnected"
            && (app["merchantId"].is_null() || self.source["merchantId"] == app["merchantId"])
    }
    pub fn retry(&self, tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
        delivery::finish(tx, &self.job, now, Some("reconciliation_failed"))
    }
    pub fn complete(
        &self,
        tx: &impl Transaction,
        rows: &[V],
        status: Option<&str>,
        now: OffsetDateTime,
        sign: impl Fn(&[u8]) -> String,
    ) -> Result<()> {
        delivery::current(tx, &self.job, now)?;
        let source = &self.source;
        let id = string(&source["id"])?;
        if tx.get(self.kind, id)?.as_ref() != Some(source) {
            return Err(Error::StaleRevision);
        }
        let provider = string(&source["providerOrderId"])?;
        let mut order = if !self.is_payment() {
            Some(source.clone())
        } else if let Some(key) = source["checkoutId"].as_str() {
            Some(tx.get("checkout", key)?.ok_or(Error::InvalidRecord)?)
        } else {
            None
        };
        if let Some(o) = order.as_mut() {
            if !same(o, source)
                || o["connectionId"] != source["connectionId"]
                || o["providerOrderId"] != provider
                || o["merchantId"] != source["merchantId"]
            {
                return Err(Error::ForeignScope);
            }
            if !self.is_payment() && !o["billing"].is_null() {
                let state = status
                    .filter(|s| {
                        matches!(
                            *s,
                            "ACTIVE"
                                | "APPROVED"
                                | "APPROVAL_PENDING"
                                | "SUSPENDED"
                                | "CANCELLED"
                                | "EXPIRED"
                        )
                    })
                    .ok_or(Error::InvalidRecord)?;
                o["subscriptionState"] = json!(state);
                tx.update("checkout", o)?;
            }
            if rows.is_empty() && !self.is_payment() && o["state"] == "pending" {
                match status {
                    Some("VOIDED" | "CANCELLED" | "EXPIRED") => {
                        o["state"] = json!("failed");
                        tx.update("checkout", o)?;
                    }
                    Some("APPROVED") if o["billing"].is_null() => {
                        member::session::checkout::schedule(tx, o, id, &stamp(now)?)?
                    }
                    Some("COMPLETED") | None => return Err(Error::WorkUnavailable),
                    _ => {}
                }
            }
        }
        if self.is_payment() && rows.is_empty() {
            return Err(Error::WorkUnavailable);
        }
        let recurring = order.as_ref().is_some_and(|o| !o["billing"].is_null());
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            let capture = string(&row["captureId"])?;
            if !seen.insert(capture)
                || row["orderId"] != provider
                || row["merchantId"] != source["merchantId"]
                || (self.is_payment()
                    && !recurring
                    && row["captureId"] != source["providerPaymentId"])
            {
                return Err(Error::ForeignScope);
            }
            let (payment, verified) = if let Some(original) = &order {
                let current = tx
                    .get("checkout", string(&original["id"])?)?
                    .ok_or(Error::InvalidRecord)?;
                let mut evidence = row.clone();
                if !recurring
                    && (rows.len() > 1
                        || tx.list("payment")?.iter().any(|p| {
                            p["checkoutId"] == current["id"] && p["providerPaymentId"] != capture
                        }))
                {
                    evidence["unsupported"] = json!(true);
                }
                let result = settlement::reconcile(tx, &current, &[evidence], None, now)?;
                (
                    result
                        .payments
                        .into_iter()
                        .next()
                        .ok_or(Error::InvalidRecord)?,
                    result.verified,
                )
            } else {
                let event = tx
                    .get("event", string(&source["notificationEventId"])?)?
                    .ok_or(Error::InvalidRecord)?;
                if !same(&event, source) || event["connectionId"] != source["connectionId"] {
                    return Err(Error::ForeignScope);
                }
                settlement::external(tx, &event, row, now, &sign)?
            };
            if verified {
                tx.record_verified_payment(&payment)?;
            }
        }
        delivery::finish(tx, &self.job, now, None)
    }
}
