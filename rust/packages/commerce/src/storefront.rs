//! Public discovery. The host applies current creator and content policy
//! before exposing any candidate and supplies only public catalogue metadata.
use super::*;
use std::collections::HashMap;

/// Preserve first-seen family order. A hidden latest version supersedes
/// every earlier public version.
pub(crate) fn published(tx: &impl Transaction, owner: &str, environment: &str) -> Result<Vec<V>> {
    if owner.is_empty() || !matches!(environment, "sandbox" | "live") {
        return Err(Error::ForeignScope);
    }
    let mut positions = HashMap::<String, usize>::new();
    let mut rows = Vec::<V>::new();
    for offer in tx.list("offer")? {
        if offer["deploymentId"] != tx.deployment()
            || offer["ownerId"] != owner
            || offer["environment"] != environment
        {
            continue;
        }
        let family = string(&offer["offerId"])?;
        let version = offer["version"].as_u64().ok_or(Error::InvalidRecord)?;
        if let Some(&index) = positions.get(family) {
            if rows[index]["version"]
                .as_u64()
                .ok_or(Error::InvalidRecord)?
                < version
            {
                rows[index] = offer;
            }
        } else {
            positions.insert(family.to_owned(), rows.len());
            rows.push(offer);
        }
    }
    rows.retain(|row| row["published"] == true);
    Ok(rows)
}

fn project(row: &V, fields: &[&str]) -> V {
    let mut out = json!({});
    for field in fields {
        if let Some(value) = row.get(*field) {
            out[*field] = value.clone();
        }
    }
    out
}

fn candidate(tx: &impl Transaction, offer: &V) -> Result<V> {
    let mut row = project(
        offer,
        &[
            "deploymentId",
            "ownerId",
            "environment",
            "id",
            "createdAt",
            "updatedAt",
            "offerId",
            "version",
            "slug",
            "title",
            "description",
            "supportEmail",
            "currency",
            "amountMinor",
            "terms",
            "published",
            "billing",
            "durationSeconds",
            "financialOfferVersionId",
            "commandHash",
            "contentSourceRevision",
        ],
    );
    for field in ["files", "previews", "collectionRoots"] {
        if let Some(values) = offer.get(field) {
            for value in array(values)? {
                string(value)?;
            }
            row[field] = values.clone();
        }
    }
    let benefits = array(&offer["benefits"])?;
    row["benefits"] = json!(
        benefits
            .iter()
            .map(|b| project(b, &["type", "resourceId", "guildId", "roleId"]))
            .collect::<Vec<_>>()
    );
    let mut files = vec![];
    for file in array(&offer["files"])? {
        let id = string(file)?;
        let asset = tx
            .get("asset", id)?
            .filter(|asset| asset["id"] == id && same(asset, offer));
        let label = asset
            .as_ref()
            .and_then(|a| a["label"].as_str())
            .unwrap_or("Unavailable item");
        files.push(json!({"id":id,"label":label}));
    }
    row["includedFiles"] = json!(files);
    let ready = match offer["connectionId"].as_str().filter(|s| !s.is_empty()) {
        None => false,
        Some(id) => tx.checkout_connection(id)?.is_some_and(|app| {
            app["id"] == id
                && same(&app, offer)
                && app["acceptsCheckouts"] == true
                && app["drainingUntil"].is_null()
                && matches!(app["state"].as_str(), Some("configured" | "verified"))
                && (offer["merchantId"].is_null() || app["merchantId"] == offer["merchantId"])
        }),
    };
    row["availableForCheckout"] = json!(ready);
    if offer["external"].is_object() {
        let mut external = project(
            &offer["external"],
            &["url", "mappingId", "validatedAt", "evidenceId"],
        );
        external["automatic"] = json!(
            ready
                && external["validatedAt"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
        );
        row["external"] = external;
    }
    Ok(row)
}

/// The policy callback can reject a candidate or add collection metadata.
/// No external I/O runs inside the commerce transaction. Recheck the final
/// snapshots so a concurrently withdrawn offer cannot be published.
pub fn discover(
    repo: &mut impl member::Repository,
    owner: &str,
    environment: &str,
    mut inspect: impl FnMut(&V) -> Result<Visibility>,
) -> Result<Vec<V>> {
    let rows = repo.transaction(|tx| published(tx, owner, environment))?;
    let mut accepted = vec![];
    for (index, row) in rows.iter().enumerate() {
        if let Visibility::Show(metadata) = inspect(row)? {
            accepted.push((index, metadata))
        }
    }
    repo.transaction(|tx| {
        let current = published(tx, owner, environment)?;
        let by_id = current
            .iter()
            .map(|row| Ok((string(&row["id"])?, row)))
            .collect::<Result<HashMap<_, _>>>()?;
        let mut result = Vec::new();
        for (index, metadata) in accepted {
            let row = &rows[index];
            if by_id.get(string(&row["id"])?).copied() != Some(row) {
                continue;
            }
            let mut value = candidate(tx, row)?;
            if let Some(meta) = metadata {
                value["collection"] = project(
                    &meta,
                    &["title", "type", "description", "coverUrl", "coverAlt"],
                );
            }
            result.push(value);
        }
        Ok(result)
    })
}

pub enum Visibility {
    Hide,
    Show(Option<V>),
}

/// For host-side delivery only. Never serialize the returned storage record.
/// Re-read after I/O and discard bytes if the record or policy has changed.
pub fn preview(tx: &impl Transaction, id: &str) -> Result<Option<V>> {
    Ok(tx.get("asset", id)?.filter(|a| {
        a["id"] == id
            && a["deploymentId"] == tx.deployment()
            && a["publicPreview"] == true
            && a["state"] == "available"
            && string(&a["ownerId"]).is_ok()
            && matches!(a["environment"].as_str(), Some("sandbox" | "live"))
    }))
}
