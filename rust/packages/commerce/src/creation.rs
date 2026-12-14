//! Durable provider order creation. Persist the request identity before I/O.
//! A returned approval is never evidence of payment.
use super::*;
use time::{Duration, format_description::well_known::Rfc3339};

pub struct Work {
    job: V,
    order: V,
    offer: V,
}
fn job_id(scope: &V) -> String {
    key(json!([
        "job",
        scope["deploymentId"],
        scope["ownerId"],
        scope["environment"],
        "create_order",
        scope["id"]
    ]))
}

pub fn enqueue(tx: &impl Transaction, order: &V, at: &str) -> Result<bool> {
    let id = string(&order["id"])?;
    if order["deploymentId"] != tx.deployment()
        || order["state"] != "creating"
        || !order["providerOrderId"].is_null()
        || tx.get("checkout", id)?.as_ref() != Some(order)
    {
        return Err(Error::ForeignScope);
    }
    let job = job_id(order);
    if tx.get("job", &job)?.is_some() {
        return Ok(false);
    }
    delivery::queue(tx, order, "create_order", id, &job, at)?;
    Ok(true)
}

pub fn claim(tx: &impl Transaction, worker: &str, now: OffsetDateTime) -> Result<Option<Work>> {
    if worker.is_empty() {
        return Err(Error::InvalidRecord);
    }
    let Some(job) = delivery::claim(tx, worker, now, |j| j["kind"] == "create_order")? else {
        return Ok(None);
    };
    let id = string(&job["referenceId"])?;
    let mut order = tx.get("checkout", id)?.ok_or(Error::InvalidRecord)?;
    if order["id"] != id
        || !same(&order, &job)
        || order["deploymentId"] != tx.deployment()
        || job["id"] != job_id(&order)
    {
        return Err(Error::ForeignScope);
    }
    if order["state"] != "creating" || !order["providerOrderId"].is_null() {
        delivery::finish(tx, &job, now, None)?;
        return Ok(None);
    }
    let created = OffsetDateTime::parse(string(&order["createdAt"])?, &Rfc3339)
        .map_err(|_| Error::InvalidRecord)?;
    if job["attempts"].as_u64().ok_or(Error::InvalidRecord)? > 1
        && now - created > Duration::hours(5)
    {
        let reason = "provider_create_idempotency_window_elapsed";
        order["state"] = json!("needs_review");
        order["reviewReason"] = json!(reason);
        tx.update("checkout", &order)?;
        tx.insert("audit",&extend(base(&order,&Uuid::new_v4().to_string(),&stamp(now)?),json!({"actorId":"worker","action":"checkout.needs_review","resourceId":id,"reason":reason})),None)?;
        delivery::finish(tx, &job, now, None)?;
        return Ok(None);
    }
    for field in [
        "customerId",
        "reference",
        "connectionId",
        "ownerId",
        "currency",
        "captureRequestId",
    ] {
        string(&order[field])?;
    }
    let version = string(&order["offerVersionId"])?;
    let offer = tx.get("offer", version)?.ok_or(Error::InvalidRecord)?;
    if !same(&order, &offer)
        || offer["id"] != version
        || order["connectionId"] != offer["connectionId"]
        || order["currency"] != offer["currency"]
        || order["billing"] != offer["billing"]
        || (!offer["merchantId"].is_null() && order["merchantId"] != offer["merchantId"])
    {
        return Err(Error::ForeignScope);
    }
    Ok(Some(Work { job, order, offer }))
}
impl Work {
    pub fn id(&self) -> &str {
        self.job["id"].as_str().unwrap()
    }
    pub fn order(&self) -> &V {
        &self.order
    }
    pub fn offer(&self) -> &V {
        &self.offer
    }
    pub fn current(&self, tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
        delivery::current(tx, &self.job, now)?;
        if tx.get("checkout", string(&self.order["id"])?)?.as_ref() != Some(&self.order)
            || tx.get("offer", string(&self.offer["id"])?)?.as_ref() != Some(&self.offer)
        {
            return Err(Error::StaleRevision);
        }
        Ok(())
    }
    pub fn retry(&self, tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
        delivery::finish(tx, &self.job, now, Some("provider_creation_unconfirmed"))
    }
    /// The host must check the original credentials and bind the confirmed
    /// merchant in this same transaction, rolling back on any failure.
    pub fn complete(&self, tx: &impl Transaction, result: &V, now: OffsetDateTime) -> Result<()> {
        self.current(tx, now)?;
        let mut order = self.order.clone();
        let merchant = string(&result["merchantId"])?;
        let provider = string(&result["orderId"])?;
        if !order["merchantId"].is_null() && order["merchantId"] != merchant {
            return Err(Error::ForeignScope);
        }
        let approval =
            url::Url::parse(string(&result["approvalUrl"])?).map_err(|_| Error::InvalidRecord)?;
        let valid = matches!(
            (order["environment"].as_str(), approval.host_str()),
            (
                Some("sandbox"),
                Some("www.sandbox.paypal.com" | "sandbox.paypal.com")
            ) | (Some("live"), Some("www.paypal.com" | "paypal.com"))
        );
        if !valid
            || approval.scheme() != "https"
            || !approval.username().is_empty()
            || approval.password().is_some()
            || approval.port().is_some()
        {
            return Err(Error::InvalidRecord);
        }
        if tx.list("checkout")?.iter().any(|other| {
            other["id"] != order["id"]
                && other["environment"] == order["environment"]
                && other["merchantId"] == merchant
                && other["providerOrderId"] == provider
        }) {
            return Err(Error::ForeignScope);
        }
        if !order["billing"].is_null() {
            order["providerPlanId"] = json!(string(&result["planId"])?);
        } else if !result["planId"].is_null() {
            return Err(Error::InvalidRecord);
        }
        order["providerOrderId"] = json!(provider);
        order["approvalUrl"] = result["approvalUrl"].clone();
        order["merchantId"] = json!(merchant);
        order["state"] = json!("pending");
        tx.update("checkout", &order)?;
        delivery::finish(tx, &self.job, now, None)
    }
}
