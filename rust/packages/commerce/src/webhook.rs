//! Durable inbox for independently verified provider notifications.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub enum Receipt {
    Accepted,
    Duplicate,
}

/// The caller must verify the original payload with the exact current
/// connection and abort the transaction on any error. No access is granted here.
pub fn accept_verified(
    tx: &impl Transaction,
    connection: &V,
    raw: &str,
    at: OffsetDateTime,
) -> Result<Receipt> {
    let app = string(&connection["id"])?;
    let environment = string(&connection["environment"])?;
    if connection["deploymentId"] != tx.deployment()
        || !matches!(environment, "live" | "sandbox")
        || connection["state"] == "disconnected"
        || raw.len() > 1024 * 1024
    {
        return Err(Error::ForeignScope);
    }
    string(&connection["ownerId"])?;
    string(&connection["webhookId"])?;
    let body: V = serde_json::from_str(raw.strip_prefix('\u{feff}').unwrap_or(raw))
        .map_err(|_| Error::InvalidRecord)?;
    let event = string(&body["id"])?;
    if event.len() > 200
        || !event
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || !body["event_type"]
            .as_str()
            .is_some_and(|s| s.encode_utf16().count() <= 200)
    {
        return Err(Error::InvalidRecord);
    }
    let id = key(json!([app, environment, event]));
    if let Some(previous) = tx.get("event", &id)? {
        if !same(&previous, connection)
            || previous["id"] != id
            || previous["connectionId"] != app
            || previous["eventId"] != event
        {
            return Err(Error::ForeignScope);
        }
        return Ok(Receipt::Duplicate);
    }
    let now = stamp(at)?;
    let expiry = stamp(
        at.checked_add(time::Duration::days(30))
            .ok_or(Error::InvalidRecord)?,
    )?;
    let base = base(connection, &id, &now);
    let record = extend(
        base.clone(),
        json!({
            "connectionId":app,"eventId":event,"eventType":body["event_type"],"verification":"verified",
            "attempts":0,"payload":raw,"payloadExpiresAt":expiry,"state":"pending"
        }),
    );
    let job = extend(
        base,
        json!({"kind":"event","referenceId":id,"state":"pending","attempts":0,"dueAt":now}),
    );
    tx.insert("event", &record, Some(&id))?;
    tx.insert("job", &job, None)?;
    Ok(Receipt::Accepted)
}

#[cfg(feature = "access")]
mod worker;
#[cfg(feature = "access")]
pub use worker::{Claim, claim};

/// Derive the next connection revision only from an already stored,
/// settled payment. Adapters persist the revision and audit atomically.
pub fn verified_connection(tx: &impl Transaction, payment: &V, app: &V) -> Result<V> {
    let field = |name: &str| {
        payment[name]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(Error::InvalidRecord)
    };
    let id = field("id")?;
    let at = field("updatedAt")?;
    let merchant = field("merchantId")?;
    let connection = field("connectionId")?;
    if tx.get("payment", id)?.as_ref() != Some(payment)
        || !matches!(
            payment["state"].as_str(),
            Some("completed" | "partially_refunded" | "refunded" | "reversed")
        )
        || (!payment["reviewReason"].is_null()
            && payment["reviewReason"] != "partial_refund_access_remains_active")
    {
        return Err(Error::InvalidRecord);
    }
    if payment["checkoutId"].is_null() {
        let event = tx
            .get("event", field("notificationEventId")?)?
            .ok_or(Error::InvalidRecord)?;
        let offer = tx
            .get("offer", field("offerVersionId")?)?
            .ok_or(Error::InvalidRecord)?;
        if event["verification"] != "verified"
            || !same(&event, payment)
            || !same(&offer, payment)
            || event["connectionId"] != connection
            || offer["connectionId"] != connection
            || offer["merchantId"] != merchant
            || !offer["billing"].is_null()
            || offer["currency"] != payment["currency"]
            || offer["amountMinor"] != payment["paidMinor"]
        {
            return Err(Error::ForeignScope);
        }
    } else {
        let order = tx
            .get("checkout", field("checkoutId")?)?
            .ok_or(Error::InvalidRecord)?;
        if order["connectionId"] != connection
            || order["merchantId"] != merchant
            || order["ownerId"] != payment["ownerId"]
            || order["environment"] != payment["environment"]
            || order["providerOrderId"] != payment["providerOrderId"]
            || order["state"] != "completed"
        {
            return Err(Error::ForeignScope);
        }
    }
    if !same(app, payment)
        || app["deploymentId"] != tx.deployment()
        || app["id"] != connection
        || (app["merchantId"] != merchant
            && !(payment["checkoutId"].is_null() && app["merchantId"].is_null()))
        || app["state"] == "disconnected"
        || string(&app["credentialReference"]).is_err()
    {
        return Err(Error::ForeignScope);
    }
    let mut row = app.clone();
    row["merchantId"] = json!(merchant);
    let revision = row["revision"]
        .as_u64()
        .filter(|n| *n < 9_007_199_254_740_991)
        .ok_or(Error::InvalidRecord)?;
    row["revision"] = json!(revision + 1);
    if row["state"] != "action_required" {
        row["state"] = json!("verified");
    }
    row["updatedAt"] = json!(at);
    row["lastVerifiedPaymentAt"] = json!(at);
    Ok(row)
}
