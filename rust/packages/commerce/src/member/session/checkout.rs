//! Member checkout status and capture requests. No provider calls occur
//! inside a transaction. A capture request schedules the existing durable job.
use super::{recovery::Actor, *};

#[derive(Clone, Copy)]
pub enum Operation {
    Status,
    Capture,
}

/// A missing or foreign customer's order has the same public outcome (404).
/// The host must run this inside a single consistent write transaction.
pub fn execute(
    tx: &impl Transaction,
    config: &Config<'_>,
    actor: &Actor<'_>,
    id: &str,
    operation: Operation,
    at: OffsetDateTime,
) -> Result<Option<V>> {
    let member = actor.customer(tx, config, at, None)?;
    let customer_id = string(&member["id"])?;
    let Some(order) = tx.get("checkout", id)? else {
        return Ok(None);
    };
    if order["customerId"] != customer_id {
        return Ok(None);
    }
    if id.is_empty()
        || order["id"] != id
        || order["deploymentId"] != tx.deployment()
        || string(&order["ownerId"]).is_err()
        || !matches!(order["environment"].as_str(), Some("sandbox" | "live"))
    {
        return Err(Error::ForeignScope);
    }
    let now = stamp(at)?;
    match operation {
        Operation::Capture => {
            let state = string(&order["state"])?;
            if state == "pending" {
                schedule(tx, &order, id, &now)?;
            }
            Ok(Some(json!({"state":state})))
        }
        Operation::Status => status(tx, &order, id, customer_id, &now).map(Some),
    }
}

pub(crate) fn schedule(tx: &impl Transaction, order: &V, id: &str, now: &str) -> Result<()> {
    let job_id = key(json!([
        "job",
        tx.deployment(),
        order["ownerId"],
        order["environment"],
        "capture",
        id
    ]));
    let Some(mut job) = tx.get("job", &job_id)? else {
        return crate::delivery::queue(tx, order, "capture", id, &job_id, now);
    };
    if !same(&job, order)
        || job["id"] != job_id
        || job["kind"] != "capture"
        || job["referenceId"] != id
    {
        return Err(Error::ForeignScope);
    }
    if matches!(job["state"].as_str(), Some("pending" | "failed")) {
        job["state"] = json!("pending");
        job["dueAt"] = json!(now);
        job.as_object_mut()
            .ok_or(Error::InvalidRecord)?
            .remove("lastError");
        tx.update("job", &job)?;
    }
    Ok(())
}

fn status(tx: &impl Transaction, order: &V, id: &str, customer: &str, now: &str) -> Result<V> {
    let payments: Vec<_> = tx
        .list("payment")?
        .into_iter()
        .filter(|p| p["checkoutId"] == id)
        .collect();
    let mut ids = std::collections::HashSet::new();
    for payment in &payments {
        if !same(payment, order) {
            return Err(Error::ForeignScope);
        }
        ids.insert(string(&payment["id"])?);
    }
    let grants = tx.list("entitlement")?;
    let mut purchases = vec![];
    let mut gallery = None;
    for purchase in tx.list("purchase")? {
        if purchase["customerId"] != customer
            || !purchase["paymentId"]
                .as_str()
                .is_some_and(|s| ids.contains(s))
        {
            continue;
        }
        if !same(&purchase, order) {
            return Err(Error::ForeignScope);
        }
        let purchase_id = string(&purchase["id"])?;
        if gallery.is_none() && purchase["state"] == "active" {
            for g in &grants {
                if g["customerId"] == customer
                    && g["purchaseId"] == purchase_id
                    && g["benefit"]["type"] == "gallery"
                    && same(g, order)
                    && active(g, now)?
                {
                    gallery = Some(purchase_id.to_owned());
                    break;
                }
            }
        }
        purchases.push(purchase);
    }
    let mut out = json!({"order":order,"payments":payments,"purchases":purchases});
    if let Some(gallery) = gallery {
        out["collectionPurchaseId"] = json!(gallery);
    }
    let version = string(&order["offerVersionId"])?;
    if let Some(offer) = tx.get("offer", version)? {
        if !same(&offer, order) || offer["id"] != version {
            return Err(Error::ForeignScope);
        }
        out["purchasePageUrl"] = json!(format!(
            "/buy/{}/{}?environment={}",
            string(&offer["ownerId"])?,
            string(&offer["slug"])?,
            string(&offer["environment"])?
        ));
    }
    Ok(out)
}
pub mod submission;
