use super::*;
use uuid::Uuid;
pub const RETRY_MESSAGE: &str = "Storage cleanup could not finish. Automatic retry is scheduled.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleanup {
    pub file_id: String,
    pub next_attempt_at: String,
}
pub fn cleanup_due(file: &Value) -> Result<Option<&str>> {
    if file["uploadState"] != "cancelled" {
        return Ok(None);
    }
    let cancellation = &file["cancellation"];
    let due = cancellation["nextCleanupAt"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| cancellation["requestedAt"].as_str())
        .ok_or(Error::InvalidRecord)?;
    instant(due)?;
    Ok(Some(due))
}

/// The cleanup queue is derived entirely from the current cancellation rows.
/// A missing or changed cancellation needs no independent queue deletion.
pub fn cleanup_jobs(
    scope: Scope<'_>,
    files: &[Value],
    now: &str,
    limit: usize,
) -> Result<Vec<Cleanup>> {
    scope.validate()?;
    instant(now)?;
    if !(1..=100).contains(&limit) {
        return Err(Error::InvalidRecord);
    }
    let locale: icu_locale_core::Locale = "en-US".parse().map_err(|_| Error::Unavailable)?;
    let collator = icu_collator::Collator::try_new(locale.into(), Default::default())
        .map_err(|_| Error::Unavailable)?;
    let mut seen = std::collections::HashSet::new();
    let mut jobs = Vec::new();
    for file in files {
        let id = text(&file["fileId"])?;
        if file["creatorId"] != scope.creator || !seen.insert(id) {
            return Err(Error::Scope);
        }
        if let Some(due) = cleanup_due(file)?
            && due <= now
        {
            jobs.push(Cleanup {
                file_id: id.into(),
                next_attempt_at: due.into(),
            })
        }
    }
    jobs.sort_by(|a, b| {
        a.next_attempt_at
            .cmp(&b.next_attempt_at)
            .then_with(|| collator.compare(&a.file_id, &b.file_id))
    });
    jobs.truncate(limit);
    Ok(jobs)
}

/// Return the exact source replacement and one append-only audit. A successful
/// attempt schedules a later inspection too, since late bytes remain possible.
pub fn cleanup_records(
    scope: Scope<'_>,
    file: &Value,
    now: i64,
    failed: bool,
) -> Result<(Value, Value)> {
    scope.validate()?;
    let file_id = text(&file["fileId"])?;
    let when = iso(now)?;
    if file["creatorId"] != scope.creator
        || cleanup_due(file)?.is_none_or(|due| due > when.as_str())
    {
        return Err(Error::Conflict);
    }
    let revision = natural(&file["revision"])?;
    let attempts = file["cancellation"]
        .get("cleanupAttempts")
        .map(natural)
        .transpose()?
        .unwrap_or(0);
    if revision == 0 || revision == MAX_SAFE || attempts == MAX_SAFE {
        return Err(Error::InvalidRecord);
    }
    let delay = (60_000i64 << attempts.min(11)).min(86_400_000);
    let next = iso(now.checked_add(delay).ok_or(Error::InvalidRecord)?)?;
    let mut updated = file.clone();
    updated["revision"] = json!(revision + 1);
    updated["updatedAt"] = json!(when);
    let cancellation = &mut updated["cancellation"];
    cancellation["lastCleanupAt"] = json!(when);
    cancellation["nextCleanupAt"] = json!(next);
    cancellation["cleanupAttempts"] = json!(attempts + 1);
    if failed {
        cancellation["cleanupError"] = json!(RETRY_MESSAGE)
    } else {
        cancellation
            .as_object_mut()
            .ok_or(Error::InvalidRecord)?
            .remove("cleanupError");
    }
    let action = if failed {
        "source_file.upload.cleanup_failed"
    } else {
        "source_file.upload.cleanup_attempted"
    };
    let audit = json!({"auditId":Uuid::new_v4().to_string(),"actorUserId":"system:source-upload-cleanup",
        "actorRole":"admin","action":action,"createdAt":when,"detail":{"fileId":file_id,"creatorId":scope.creator,
        "automatic":true,"nextAttemptAt":next,"revision":revision+1}});
    Ok((updated, audit))
}

#[allow(async_fn_in_trait)]
pub trait CleanupStore: UploadStore + Originals {
    /// One complete scoped snapshot, including inactive Creator cleanup.
    async fn files(&self, scope: Scope<'_>) -> Result<Vec<Value>>;
    /// Check original revision and payload, update just this source and append
    /// the audit in one transaction. This confers no other edit permission.
    async fn checkpoint(
        &self,
        scope: Scope<'_>,
        prior: &Value,
        next: &Value,
        audit: &Value,
    ) -> Result<()>;
}

async fn run_one(
    host: &impl CleanupStore,
    scope: Scope<'_>,
    job: Cleanup,
    clock: &impl Fn() -> i64,
) -> Result<Option<Cleanup>> {
    let Some(file) = host.file(scope, &job.file_id).await? else {
        return Ok(None);
    };
    if file["creatorId"] != scope.creator || file["fileId"] != job.file_id {
        return Err(Error::Scope);
    }
    if cleanup_due(&file)? != Some(job.next_attempt_at.as_str()) {
        return Ok(None);
    }
    let failed = lifecycle::purge_source(host, scope, &job.file_id, &file, clock)
        .await
        .is_err();
    let (next, audit) = cleanup_records(scope, &file, clock(), failed)?;
    host.checkpoint(scope, &file, &next, &audit).await?;
    Ok(Some(Cleanup {
        file_id: job.file_id,
        next_attempt_at: text(&next["cancellation"]["nextCleanupAt"])?.into(),
    }))
}

pub async fn run_cleanup(
    host: &impl CleanupStore,
    scope: Scope<'_>,
    limit: usize,
    clock: impl Fn() -> i64,
) -> Result<Vec<Cleanup>> {
    scope.validate()?;
    if !(1..=100).contains(&limit) {
        return Err(Error::InvalidRecord);
    }
    let through = iso(clock())?;
    let jobs = cleanup_jobs(scope, &host.files(scope).await?, &through, limit)?;
    let mut completed = Vec::new();
    let mut failed = None;
    for job in jobs {
        match Box::pin(run_one(host, scope, job, &clock)).await {
            Ok(Some(result)) => completed.push(result),
            Ok(None) => {}
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    failed.map_or(Ok(completed), Err)
}
