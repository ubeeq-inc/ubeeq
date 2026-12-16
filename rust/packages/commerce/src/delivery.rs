use super::*;

pub(super) fn queue(
    tx: &impl Transaction,
    scope: &V,
    kind: &str,
    reference: &str,
    id: &str,
    now: &str,
) -> Result<()> {
    if tx.get("job", id)?.is_none() {
        tx.insert("job",&extend(base(scope,id,now),json!({"kind":kind,"referenceId":reference,"state":"pending","attempts":0,"dueAt":now})),None)?;
    }
    Ok(())
}
pub(super) fn queue_roles(
    tx: &impl Transaction,
    scope: &V,
    customer: &str,
    now: &str,
) -> Result<()> {
    let owned = |r: &V| r["customerId"] == customer && same(r, scope);
    if tx
        .list("entitlement")?
        .iter()
        .any(|g| owned(g) && g["benefit"]["type"] == "discord_role")
        || tx.list("discordRole")?.iter().any(owned)
    {
        queue(
            tx,
            scope,
            "discord",
            customer,
            &Uuid::new_v4().to_string(),
            now,
        )?;
    }
    Ok(())
}

use time::{Duration, format_description::well_known::Rfc3339};
fn instant(value: &V) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(string(value)?, &Rfc3339).map_err(|_| Error::InvalidRecord)
}

pub(super) fn due(
    tx: &impl Transaction,
    now: OffsetDateTime,
    accepts: impl Fn(&V) -> bool,
) -> Result<Option<V>> {
    let mut candidate = None;
    for job in tx.list("job")? {
        if !accepts(&job) {
            continue;
        }
        let due = instant(&job["dueAt"])?;
        let ready = match job["state"].as_str() {
            Some("pending" | "failed") => due <= now,
            Some("running") => instant(&job["leaseUntil"])? <= now,
            _ => false,
        };
        if ready && candidate.as_ref().is_none_or(|(prior, _)| due < *prior) {
            candidate = Some((due, job));
        }
    }
    Ok(candidate.map(|(_, job)| job))
}

pub(super) fn claim(
    tx: &impl Transaction,
    worker: &str,
    now: OffsetDateTime,
    accepts: impl Fn(&V) -> bool,
) -> Result<Option<V>> {
    let Some(mut job) = due(tx, now, accepts)? else {
        return Ok(None);
    };
    if job["deploymentId"] != tx.deployment() {
        return Err(Error::ForeignScope);
    }
    string(&job["id"])?;
    let attempts = job["attempts"].as_u64().ok_or(Error::InvalidRecord)?;
    job["attempts"] = json!(attempts.checked_add(1).ok_or(Error::InvalidRecord)?);
    job["state"] = json!("running");
    job["leaseId"] = json!(format!("{worker}:{}", Uuid::new_v4()));
    job["leaseUntil"] = json!(stamp(
        now.checked_add(Duration::minutes(5))
            .ok_or(Error::InvalidRecord)?
    )?);
    tx.update("job", &job)?;
    Ok(Some(job))
}

pub(super) fn current(tx: &impl Transaction, job: &V, now: OffsetDateTime) -> Result<()> {
    if tx.get("job", string(&job["id"])?)?.as_ref() != Some(job)
        || OffsetDateTime::parse(string(&job["leaseUntil"])?, &Rfc3339)
            .map_err(|_| Error::InvalidRecord)?
            <= now
    {
        return Err(Error::StaleRevision);
    }
    Ok(())
}
pub(super) fn finish(
    tx: &impl Transaction,
    job: &V,
    now: OffsetDateTime,
    error: Option<&str>,
) -> Result<()> {
    finish_after(tx, job, now, error, 0)
}
pub(super) fn finish_after(
    tx: &impl Transaction,
    job: &V,
    now: OffsetDateTime,
    error: Option<&str>,
    retry_seconds: u32,
) -> Result<()> {
    current(tx, job, now)?;
    let mut row = job.clone();
    let fields = row.as_object_mut().ok_or(Error::InvalidRecord)?;
    fields.remove("leaseUntil");
    fields.remove("lastError");
    row["state"] = json!("done");
    if let Some(code) = error {
        let attempts = job["attempts"].as_u64().ok_or(Error::InvalidRecord)?;
        let delay = (1i64 << attempts.min(10))
            .min(900)
            .max(i64::from(retry_seconds.min(86400)));
        row["dueAt"] = json!(stamp(
            now.checked_add(Duration::seconds(delay))
                .ok_or(Error::InvalidRecord)?
        )?);
        if code == "provider_order_not_approved" {
            row["state"] = json!("pending");
        } else {
            row["state"] = json!("failed");
            row["lastError"] = json!(code);
            if code == "discord_membership_required" {
                return tx.update("job", &row);
            }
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
            queue(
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
