//! Customer purchase and gift history after the host refreshes collections.
//! Hosts may append public collection metadata using the original offer.
use super::*;

fn fields(row: &V, names: &[&str]) -> V {
    let mut out = json!({});
    for name in names {
        if let Some(value) = row.get(*name) {
            out[*name] = value.clone();
        }
    }
    out
}

fn related(tx: &impl Transaction, scope: &V, kind: &str, id: &V) -> Result<Option<V>> {
    if id.is_null() {
        return Ok(None);
    }
    let row = tx.get(kind, string(id)?)?;
    if row
        .as_ref()
        .is_some_and(|r| !same(scope, r) || r["id"] != *id)
    {
        return Err(Error::ForeignScope);
    }
    Ok(row)
}

fn describe(tx: &impl Transaction, row: &V, kind: &str, now: &str) -> Result<V> {
    if row["deploymentId"] != tx.deployment() {
        return Err(Error::ForeignScope);
    }
    string(&row["ownerId"])?;
    string(&row["environment"])?;
    let id = string(&row["id"])?;
    let purchase = kind == "purchase";
    let mut out = if purchase {
        fields(row, &["id", "ownerId", "environment", "state", "createdAt"])
    } else {
        row.clone()
    };
    let version = if row["contentOfferVersionId"].is_null() {
        &row["offerVersionId"]
    } else {
        &row["contentOfferVersionId"]
    };
    let original = related(tx, row, "offer", &row["offerVersionId"])?;
    let current = related(tx, row, "offer", version)?;
    let mut files = vec![];
    if let Some(offer) = current.as_ref().or(original.as_ref()) {
        for file in array(&offer["files"])? {
            let asset = related(tx, row, "asset", file)?;
            let label = asset
                .as_ref()
                .and_then(|a| a["label"].as_str())
                .unwrap_or("Unavailable file");
            files.push(json!({"id":file,"label":label}));
        }
    }
    out["files"] = V::Array(files);
    if let Some(offer) = original {
        out["offer"] = offer;
    }
    if let Some(offer) = current {
        out["contentOffer"] = offer;
    }
    let reference = if purchase { "purchaseId" } else { "giftId" };
    let mut grants = vec![];
    let mut guilds = std::collections::HashSet::new();
    for grant in tx.list("entitlement")? {
        if grant[reference] != id {
            continue;
        }
        if !same(row, &grant) || grant["customerId"] != row["customerId"] {
            return Err(Error::ForeignScope);
        }
        if purchase && grant["benefit"]["type"] == "discord_role" && active(&grant, now)? {
            guilds.insert(string(&grant["benefit"]["guildId"])?.to_owned());
        }
        grants.push(grant);
    }
    out["entitlements"] = V::Array(grants);
    if !purchase {
        return Ok(out);
    }
    if let Some(payment) = related(tx, row, "payment", &row["paymentId"])? {
        if let Some(order) = related(tx, row, "checkout", &payment["checkoutId"])? {
            if order["customerId"] != row["customerId"] {
                return Err(Error::ForeignScope);
            }
            if !order["billing"].is_null() {
                out["subscription"] = order;
            }
        }
        out["payment"] = payment;
    }
    out["packages"] = V::Array(
        tx.list("package")?
            .into_iter()
            .filter(|p| same(row, p) && p["offerVersionId"] == *version)
            .collect(),
    );
    out["discordInvites"] = V::Array(
        tx.list("guild")?
            .iter()
            .filter(|g| same(row, g) && g["guildId"].as_str().is_some_and(|s| guilds.contains(s)))
            .map(|g| fields(g, &["guildId", "inviteUrl"]))
            .collect(),
    );
    out["discordJobs"] = V::Array(
        tx.list("job")?
            .iter()
            .filter(|j| {
                same(row, j) && j["kind"] == "discord" && j["referenceId"] == row["customerId"]
            })
            .map(|j| fields(j, &["state", "lastError"]))
            .collect(),
    );
    out["discord"] = V::Array(
        tx.list("discordRole")?
            .into_iter()
            .filter(|r| same(row, r) && r["customerId"] == row["customerId"])
            .collect(),
    );
    Ok(out)
}

/// Read purchases before claiming gifts, matching the HTTP service's order.
/// Only return this response after the host transaction commits.
pub fn history(tx: &impl Transaction, subject: &str, at: OffsetDateTime) -> Result<V> {
    let now = stamp(at)?;
    let member = customer(tx, subject, &now)?;
    let owned = |kind: &str| -> Result<Vec<V>> {
        tx.list(kind)?
            .iter()
            .filter(|r| r["customerId"] == member["id"])
            .map(|r| describe(tx, r, kind, &now))
            .collect()
    };
    let purchases = owned("purchase")?;
    claim_pending(tx, &member, at, &now)?;
    let gifts = owned("gift")?;
    Ok(json!({"purchases":purchases,"gifts":gifts}))
}
