use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repair {
    pub journal_id: String,
    pub file_id: String,
    pub removal: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub struct RepairPage {
    pub selected: Vec<Repair>,
    pub cursor: Option<Value>,
}

/// Select from the complete journal and settlement inventory. Restrict the
/// candidate set before rotating. The cursor never grants storage access.
pub fn repair_page(scope: Scope<'_>, rows: &[Value], now: i64, limit: usize) -> Result<RepairPage> {
    scope.validate()?;
    if !(1..=100).contains(&limit) {
        return Err(Error::InvalidRecord);
    }
    let through = iso(now)?;
    let mut index = BTreeMap::new();
    for row in rows {
        if index.insert(text(&row["id"])?, row).is_some() {
            return Err(Error::Conflict);
        }
    }
    let cursor_id = scope.cursor_id()?;
    let cursor = index.get(cursor_id.as_str()).copied();
    let after = if let Some(row) = cursor {
        if row["namespace"] != "runtime-source-file-upload-repair"
            || row["instanceId"] != scope.instance
            || row["homeCellId"] != scope.cell
            || row["dataHomeRegion"] != scope.region
            || row["scopeId"] != scope.creator
            || row["value"]["schemaVersion"] != 1
        {
            return Err(Error::Scope);
        }
        row["value"]["after"].as_str().ok_or(Error::InvalidRecord)?
    } else {
        ""
    };
    let mut jobs = Vec::new();
    for (id, row) in &index {
        if row["namespace"] != NS
            || row["instanceId"] != scope.instance
            || row["homeCellId"] != scope.cell
            || row["scopeId"] != scope.creator
        {
            continue;
        }
        let session = Session::read(scope, row)?;
        let v = session.value();
        let removal = v.get("removal").is_some();
        if removal {
            if v["removal"].get("accountedAt").is_some() {
                continue;
            }
        } else {
            match session.phase() {
                Phase::Prepared if text(&v["expiresAt"])? > through.as_str() => continue,
                Phase::Sealed | Phase::Completed => {
                    let key = if session.phase() == Phase::Sealed {
                        "closureIntentId"
                    } else {
                        "usageIntentId"
                    };
                    let Some(intent) = index.get(text(&v[key])?) else {
                        continue;
                    };
                    if intent["value"]["state"] != "pending" {
                        continue;
                    }
                    if intent["scopeId"] != scope.creator
                        || intent["instanceId"] != scope.instance
                        || intent["homeCellId"] != scope.cell
                        || intent["dataHomeRegion"] != scope.region
                        || intent["value"]["input"]["idempotencyKey"] != session.accounting_key()
                    {
                        return Err(Error::Conflict);
                    }
                }
                _ => {}
            }
        }
        jobs.push(Repair {
            journal_id: (*id).into(),
            file_id: session.file_id().into(),
            removal,
        })
    }
    let start = jobs.partition_point(|job| job.journal_id.as_str() <= after);
    jobs.rotate_left(start);
    jobs.truncate(limit);
    Ok(RepairPage {
        selected: jobs,
        cursor: cursor.cloned(),
    })
}

#[allow(async_fn_in_trait)]
pub trait RepairStore: UploadStore + Originals {
    /// Complete repository read, including the cursor and accounting intents.
    async fn records(&self, scope: Scope<'_>) -> Result<Vec<Value>>;
    /// Create-if-absent or compare the observed cursor revision. Only an
    /// actual competing cursor writer may be reported as Conflict.
    async fn advance(&self, scope: Scope<'_>, prior: Option<&Value>, last: &Repair) -> Result<()>;
}

pub async fn repair_turn(
    host: &impl RepairStore,
    scope: Scope<'_>,
    limit: usize,
    clock: impl Fn() -> i64,
) -> Result<usize> {
    scope.validate()?;
    if !(1..=100).contains(&limit) {
        return Err(Error::InvalidRecord);
    }
    let records = host.records(scope).await?;
    let page = repair_page(scope, &records, clock(), limit)?;
    let mut failure = None;
    for job in &page.selected {
        let result = if job.removal {
            Box::pin(purge_cancelled(host, scope, &job.file_id, &clock))
                .await
                .map(|_| ())
        } else {
            Box::pin(recover(host, scope, &job.file_id, &clock))
                .await
                .map(|_| ())
        };
        if let Err(error) = result {
            failure.get_or_insert(error);
        }
    }
    if let Some(last) = page.selected.last() {
        match host.advance(scope, page.cursor.as_ref(), last).await {
            Ok(()) | Err(Error::Conflict) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(page.selected.len()), Err)
}
