//! Transactional work performed before delivery. Only short-lived records and
//! expired raw event bodies are removable. Keep financial and audit evidence.
use crate::{
    Error, Result, Transaction, V, base, delivery, discord, extend, json, key,
    member::session::{
        credentials::count_attempt,
        customer_profile::{Ephemeral, Erasure},
    },
    reconciliation, stamp, string,
};
use std::collections::BTreeSet;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

/// The caller cannot turn a cleanup receipt into an arbitrary delete.
pub struct ExpiredCounter(V);
impl ExpiredCounter {
    pub fn verify<'a>(&'a self, tx: &impl Transaction) -> Result<&'a str> {
        let id = string(&self.0["id"])?;
        if self.0["deploymentId"] != tx.deployment()
            || tx.get("rate", id)?.as_ref() != Some(&self.0)
        {
            return Err(Error::StaleRevision);
        }
        Ok(id)
    }
}

pub trait Store: Erasure {
    /// Verify the exact counter inside this transaction before removing
    /// its rate row and any corresponding secondary entries.
    fn remove_counter(&self, expired: &ExpiredCounter) -> Result<()>;
}

fn time(value: &V) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(string(value)?, &Rfc3339).map_err(|_| Error::InvalidRecord)
}
fn scoped(tx: &impl Transaction, row: &V) -> Result<()> {
    if row["deploymentId"] != tx.deployment()
        || !matches!(row["environment"].as_str(), Some("live" | "sandbox"))
    {
        return Err(Error::ForeignScope);
    }
    string(&row["ownerId"])?;
    string(&row["id"])?;
    Ok(())
}

fn backlog(tx: &impl Transaction, now: OffsetDateTime) -> Result<()> {
    let mut seen = BTreeSet::new();
    let at = stamp(now)?;
    for job in tx.list("job")? {
        if job["state"] == "done" || now - time(&job["createdAt"])? <= Duration::minutes(15) {
            continue;
        }
        scoped(tx, &job)?;
        let owner = string(&job["ownerId"])?;
        let subject = key(json!([owner, job["environment"]]));
        if !seen.insert(subject.clone())
            || !count_attempt(tx, "backlog_alert", &subject, 1, Duration::hours(1), now)?
        {
            continue;
        }
        let audit = extend(
            base(&job, &Uuid::new_v4().to_string(), &at),
            json!({
                "actorId":"worker","action":"operations.reconciliation_backlog","resourceId":owner,
            }),
        );
        tx.insert("audit", &audit, None)?;
        let day = key(json!([
            "backlog",
            owner,
            now.unix_timestamp().div_euclid(86400)
        ]));
        let id = key(json!([
            "job",
            tx.deployment(),
            owner,
            job["environment"],
            "creator_notice",
            day
        ]));
        delivery::queue(tx, &job, "creator_notice", owner, &id, &at)?;
    }
    Ok(())
}

fn expire(tx: &impl Store, now: OffsetDateTime) -> Result<()> {
    for mut row in tx.list("event")? {
        scoped(tx, &row)?;
        if row["payload"].as_str().is_some_and(|s| !s.is_empty())
            && time(&row["payloadExpiresAt"])? <= now
        {
            row.as_object_mut()
                .ok_or(Error::InvalidRecord)?
                .remove("payload");
            tx.update("event", &row)?;
        }
    }
    for row in tx.list("rate")? {
        scoped(tx, &row)?;
        if row["ownerId"] != "system" || row["environment"] != "live" {
            return Err(Error::ForeignScope);
        }
        if now - time(&row["windowAt"])? > Duration::days(1) {
            tx.remove_counter(&ExpiredCounter(row))?;
        }
    }
    for (kind, consume) in [
        (Ephemeral::Session, false),
        (Ephemeral::Login, false),
        (Ephemeral::EmailProof, true),
        (Ephemeral::Claim, true),
        (Ephemeral::OAuth, true),
    ] {
        for row in tx.list(kind.kind())? {
            scoped(tx, &row)?;
            if (consume && row["consumedAt"].as_str().is_some_and(|v| !v.is_empty()))
                || time(&row["expiresAt"])? <= now
            {
                tx.remove_ephemeral(kind, string(&row["id"])?)?;
            }
        }
    }
    Ok(())
}

/// Call once at the start of a scheduler pass. Network I/O, secret cleanup
/// and delivery itself must stay outside this repository transaction.
pub fn schedule(tx: &impl Store, now: OffsetDateTime, include_discord: bool) -> Result<()> {
    reconciliation::schedule(tx, now, 100, 30)?;
    backlog(tx, now)?;
    if include_discord {
        discord::schedule(tx, now, 100)?;
    }
    expire(tx, now)
}
