//! Lease an event before provider I/O. Settle and acknowledge in one write.
use super::*;
use time::format_description::well_known::Rfc3339;

pub struct Claim {
    job: V,
    event: V,
}

pub fn claim(tx: &impl Transaction, worker: &str, now: OffsetDateTime) -> Result<Option<Claim>> {
    if worker.trim().is_empty() {
        return Err(Error::InvalidRecord);
    }
    let Some(job) = delivery::claim(tx, worker, now, |j| j["kind"] == "event")? else {
        return Ok(None);
    };
    let id = string(&job["referenceId"])?;
    let mut event = tx.get("event", id)?.ok_or(Error::InvalidRecord)?;
    if job["id"] != id
        || event["id"] != id
        || !same(&event, &job)
        || event["verification"] != "verified"
        || key(json!([
            string(&event["connectionId"])?,
            event["environment"],
            string(&event["eventId"])?
        ])) != id
    {
        return Err(Error::ForeignScope);
    }
    event["attempts"] = job["attempts"].clone();
    tx.update("event", &event)?;
    Ok(Some(Claim { job, event }))
}
const APPROVED: &str = "CHECKOUT.ORDER.APPROVED";
const REVOKED: &str = "CHECKOUT.PAYMENT-APPROVAL.REVERSED";
fn remote(kind: &str) -> bool {
    [
        "PAYMENT.CAPTURE.",
        "PAYMENT.REFUND.",
        "CUSTOMER.DISPUTE.",
        "PAYMENT.SALE.",
        "BILLING.SUBSCRIPTION.",
    ]
    .iter()
    .any(|p| kind.starts_with(p))
}

impl Claim {
    pub fn id(&self) -> &str {
        self.job["id"].as_str().unwrap()
    }
    pub fn connection_id(&self) -> &str {
        self.event["connectionId"].as_str().unwrap()
    }
    pub fn matches_connection(&self, app: &V) -> bool {
        same(app, &self.event)
            && app["id"] == self.connection_id()
            && app["state"] != "disconnected"
    }
    fn body(&self, now: OffsetDateTime) -> Result<V> {
        let raw = string(&self.event["payload"])?;
        let expires = OffsetDateTime::parse(string(&self.event["payloadExpiresAt"])?, &Rfc3339)
            .map_err(|_| Error::InvalidRecord)?;
        if expires <= now {
            return Err(Error::InvalidRecord);
        }
        let body: V = serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap_or(raw))
            .map_err(|_| Error::InvalidRecord)?;
        if body["id"] != self.event["eventId"] || body["event_type"] != self.event["eventType"] {
            return Err(Error::ForeignScope);
        }
        Ok(body)
    }
    /// Return only the verified resource needed for independent provider reads.
    pub fn request(&self, now: OffsetDateTime) -> Result<Option<(&str, V)>> {
        if self.event["state"] == "processed" {
            return Ok(None);
        }
        let mut body = self.body(now)?;
        let kind = self.event["eventType"]
            .as_str()
            .ok_or(Error::InvalidRecord)?;
        Ok(remote(kind).then(|| (kind, body["resource"].take())))
    }
    fn current(&self, tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
        delivery::current(tx, &self.job, now)?;
        if self.event["deploymentId"] != tx.deployment()
            || tx.get("event", self.id())?.as_ref() != Some(&self.event)
        {
            return Err(Error::StaleRevision);
        }
        Ok(())
    }
    fn order(&self, tx: &impl Transaction, provider: &str) -> Result<Option<V>> {
        let mut matches = tx.list("checkout")?.into_iter().filter(|row| {
            same(row, &self.event)
                && row["connectionId"] == self.connection_id()
                && row["providerOrderId"] == provider
        });
        let first = matches.next();
        if matches.next().is_some() {
            return Err(Error::InvalidRecord);
        }
        Ok(first)
    }
    /// Supply only independent provider evidence from this event's connection.
    /// The host must fence credential changes and roll back the entire transaction on error.
    pub fn complete(&self, tx: &impl Transaction, rows: &[V], now: OffsetDateTime) -> Result<()> {
        self.settle(tx, rows, now, None)
    }

    /// Enable external purchases with the same scoped proof signer as member recovery.
    pub fn complete_with_claims(
        &self,
        tx: &impl Transaction,
        rows: &[V],
        now: OffsetDateTime,
        sign: impl Fn(&[u8]) -> String,
    ) -> Result<()> {
        self.settle(tx, rows, now, Some(&sign))
    }

    fn settle(
        &self,
        tx: &impl Transaction,
        rows: &[V],
        now: OffsetDateTime,
        sign: Option<&dyn Fn(&[u8]) -> String>,
    ) -> Result<()> {
        self.current(tx, now)?;
        if self.event["state"] == "processed" {
            return delivery::finish(tx, &self.job, now, None);
        }
        let body = self.body(now)?;
        let kind = self.event["eventType"]
            .as_str()
            .ok_or(Error::InvalidRecord)?;
        let mut review = false;
        if remote(kind) {
            let recurring =
                kind.starts_with("BILLING.SUBSCRIPTION.") || kind.starts_with("PAYMENT.SALE.");
            if rows.is_empty() && !kind.starts_with("BILLING.SUBSCRIPTION.") {
                return Err(Error::InvalidRecord);
            }
            let mut seen = std::collections::HashSet::new();
            for evidence in rows {
                let capture = string(&evidence["captureId"])?;
                let provider = string(&evidence["orderId"])?;
                let resource = &body["resource"];
                if !seen.insert(capture)
                    || (kind.starts_with("PAYMENT.CAPTURE.")
                        && kind != "PAYMENT.CAPTURE.REFUNDED"
                        && resource["id"] != capture)
                    || (kind == "PAYMENT.CAPTURE.REVERSED" && evidence["status"] != "reversed")
                    || ((kind.starts_with("PAYMENT.REFUND.") || kind == "PAYMENT.CAPTURE.REFUNDED")
                        && string(&resource["id"])? != string(&evidence["refunds"][0]["id"])?)
                    || (kind.starts_with("CUSTOMER.DISPUTE.") && !evidence["dispute"].is_string())
                    || (kind.starts_with("BILLING.SUBSCRIPTION.") && resource["id"] != provider)
                    || (kind.starts_with("PAYMENT.SALE.")
                        && resource["billing_agreement_id"] != provider)
                {
                    return Err(Error::ForeignScope);
                }
                let Some(order) = self.order(tx, provider)? else {
                    let (payment, verified) = settlement::external(
                        tx,
                        &self.event,
                        evidence,
                        now,
                        sign.ok_or(Error::WorkUnavailable)?,
                    )?;
                    if verified {
                        tx.record_verified_payment(&payment)?;
                    }
                    review |= payment["state"] == "needs_review";
                    continue;
                };
                if recurring == order["billing"].is_null() {
                    return Err(Error::ForeignScope);
                }
                let mut row = evidence.clone();
                if !recurring
                    && tx.list("payment")?.iter().any(|p| {
                        p["checkoutId"] == order["id"] && p["providerPaymentId"] != capture
                    })
                {
                    row["unsupported"] = json!(true);
                }
                let result = settlement::reconcile(tx, &order, &[row], Some(self.id()), now)?;
                let payment = &result.payments[0];
                if result.verified {
                    tx.record_verified_payment(payment)?;
                }
                review |= payment["state"] == "needs_review";
            }
        } else {
            if !rows.is_empty() {
                return Err(Error::InvalidRecord);
            }
            if matches!(kind, APPROVED | REVOKED) {
                if let Some(mut order) = self.order(tx, string(&body["resource"]["id"])?)? {
                    if order["state"] != "completed" && order["billing"].is_null() {
                        if kind == REVOKED {
                            order["state"] = json!("failed");
                            tx.update("checkout", &order)?;
                        } else if order["state"] == "pending" {
                            member::session::checkout::schedule(
                                tx,
                                &order,
                                string(&order["id"])?,
                                &stamp(now)?,
                            )?;
                        }
                    }
                }
            }
        }
        let mut event = self.event.clone();
        event["state"] = json!(if review { "needs_review" } else { "processed" });
        event.as_object_mut().unwrap().remove("lastError");
        tx.update("event", &event)?;
        delivery::finish(tx, &self.job, now, None)
    }
    /// Retry only while the same lease owns this delivery.
    pub fn retry(&self, tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
        self.current(tx, now)?;
        let code = if self.event["payload"].is_null()
            || self.event["payloadExpiresAt"]
                .as_str()
                .is_some_and(|s| OffsetDateTime::parse(s, &Rfc3339).is_ok_and(|end| end <= now))
        {
            "event_payload_expired_recheck_required"
        } else {
            "event_reconciliation_failed"
        };
        let mut event = self.event.clone();
        event["lastError"] = json!(code);
        tx.update("event", &event)?;
        delivery::finish(tx, &self.job, now, Some(code))
    }
}
