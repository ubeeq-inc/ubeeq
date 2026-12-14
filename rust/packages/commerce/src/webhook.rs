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
