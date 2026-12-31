//! Original durable job records and queue transitions. Notifications are only
//! wakeups; the persisted record and its current lease own every operation.
pub mod upload;
#[cfg(test)]
mod upload_tests;
pub mod worker;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::future::Future;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone)]
pub struct Error {
    pub name: String,
    pub message: String,
    pub code: Option<String>,
}
impl Error {
    pub fn external(message: impl Into<String>) -> Self {
        Self {
            name: "Error".into(),
            message: message.into(),
            code: None,
        }
    }
    pub fn conflict(id: &str, revision: u64) -> Self {
        Self {
            name: "OptimisticConcurrencyError".into(),
            message: format!("Record {id} no longer has revision {revision}."),
            code: None,
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"name":self.name,"message":self.message,"code":self.code})
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
#[derive(Debug, Clone)]
pub struct Page {
    pub items: Vec<Value>,
    pub cursor: Option<Value>,
}
/// Exact prior revision is always required. The concrete store must also retain
/// the original claim or current-lease conditions in the ACCEPTING write.
#[derive(Debug, Clone)]
pub enum Condition {
    Revision,
    Claim { expired: bool, now: String },
    Leased { now: String },
}
pub trait Store {
    fn read(&self, id: &str) -> impl Future<Output = Result<Option<Value>>>;
    fn page(&self, cursor: Option<Value>) -> impl Future<Output = Result<Page>>;
    fn create(&self, value: Value) -> impl Future<Output = Result<()>>;
    fn replace(
        &self,
        prior: &Value,
        value: Value,
        condition: Condition,
    ) -> impl Future<Output = Result<()>>;
}
pub trait Notifications {
    fn available(&self, detail: Value) -> impl Future<Output = Result<()>>;
}
/// Non-serializable observation from this exact server-owned store. It must
/// still be enlisted in the SAME accepting transaction; it is not actor, source
/// or publication authority.
/// ```compile_fail
/// let _ = ubeeq_durable_jobs::ObservedLease { store: &(), record: serde_json::json!({}) };
/// ```
pub struct ObservedLease<'a, S> {
    store: &'a S,
    record: Value,
}
impl<S> ObservedLease<'_, S> {
    pub fn record_for(&self, store: &S) -> Option<&Value> {
        std::ptr::eq(self.store, store).then_some(&self.record)
    }
}
fn sha256_hex(input: &[u8]) -> String {
    Sha256::digest(input)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn job_id(input: &Value) -> Result<String> {
    let cell = text(input, "cellId")?;
    let key = text(input, "idempotencyKey")?;
    let hash = sha256_hex(format!("{cell}:{key}").as_bytes());
    Ok(format!("job-{}", &hash[..32]))
}

fn queued(input: &Value, id: &str, available: Value, at: String) -> Result<Value> {
    let mut value = json!({"id":id});
    value.as_object_mut().unwrap().extend(
        input
            .as_object()
            .ok_or_else(|| Error::external("A durable job input is required."))?
            .clone(),
    );
    value["requestCorrelationId"] = input
        .get("correlationId")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(Value::Null);
    for (k, v) in [
        ("state", json!("queued")),
        ("attempt", json!(0)),
        ("availableAt", available),
        ("revision", json!(1)),
        ("createdAt", json!(at)),
        ("updatedAt", json!(at)),
    ] {
        value[k] = v;
    }
    Ok(value)
}

fn wakeup(job: &Value) -> Value {
    json!({"id":job["id"],"type":job["type"],"cellId":job["cellId"]})
}

pub struct Queue<S, N, C, T> {
    store: S,
    notifications: N,
    clock: C,
    token: T,
}
impl<S: Store, N: Notifications, C: Fn() -> String, T: Fn() -> String> Queue<S, N, C, T> {
    pub fn new(store: S, notifications: N, clock: C, token: T) -> Self {
        Self {
            store,
            notifications,
            clock,
            token,
        }
    }
    pub fn now(&self) -> String {
        (self.clock)()
    }
    pub fn store(&self) -> &S {
        &self.store
    }
    async fn notify(&self, job: &Value) -> Result<()> {
        self.notifications.available(wakeup(job)).await
    }
    pub async fn enqueue(&self, input: &Value) -> Result<Value> {
        let id = job_id(input)?;
        if let Some(existing) = self.store.read(&id).await? {
            return Ok(public_job(existing));
        }
        let available = input
            .get("availableAt")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!((self.clock)()));
        let at = (self.clock)();
        let value = queued(input, &id, available, at)?;
        if let Err(error) = self.store.create(value.clone()).await {
            if matches!(
                error.name.as_str(),
                "OptimisticConcurrencyError" | "ConditionalCheckFailedException"
            ) && let Some(existing) = self.store.read(text(&value, "id")?).await?
            {
                return Ok(public_job(existing));
            }
            return Err(error);
        }
        self.notify(&value).await?;
        Ok(public_job(value))
    }
    pub async fn get(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.store.read(id).await?.map(public_job))
    }
    pub async fn list(&self, input: &Value) -> Result<Vec<Value>> {
        let cell = text(input, "cellId")?;
        let Some(limit) = safe(input.get("limit")) else {
            return Err(Error::external(
                "A cell and positive integer job limit are required.",
            ));
        };
        if cell.trim().is_empty() || limit < 1 {
            return Err(Error::external(
                "A cell and positive integer job limit are required.",
            ));
        }
        let mut found = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.store.page(cursor).await?;
            for job in page.items {
                if job["cellId"] == cell && matches_filter(input.get("states"), &job["state"]) {
                    found.push(public_job(job));
                    if found.len() as u64 >= limit {
                        return Ok(found);
                    }
                }
            }
            cursor = page.cursor;
            if cursor.is_none() {
                return Ok(found);
            }
        }
    }
    pub async fn lease(&self, input: &Value) -> Result<Option<Value>> {
        let cell = text(input, "cellId")?;
        let Some(seconds) = safe(input.get("leaseDurationSeconds")) else {
            return Err(Error::external(
                "A cell and positive integer lease duration are required.",
            ));
        };
        if cell.trim().is_empty() || seconds == 0 {
            return Err(Error::external(
                "A cell and positive integer lease duration are required.",
            ));
        }
        let worker = text(input, "workerId")?;
        let mut cursor = None;
        loop {
            let page = self.store.page(cursor).await?;
            for job in page.items {
                let at = (self.clock)();
                let now = millis(&at).ok_or_else(|| Error::external("Invalid time value"))?;
                if job["cellId"] != cell || !matches_filter(input.get("types"), &job["type"]) {
                    continue;
                }
                let expired = job["state"] == "leased"
                    && millis_value(&job["leaseExpiresAt"]).is_some_and(|v| v <= now);
                let available = matches!(job["state"].as_str(), Some("queued" | "retry_scheduled"))
                    && millis_value(&job["availableAt"]).is_some_and(|v| v <= now);
                if !expired && !available {
                    continue;
                }
                let token = (self.token)();
                let mut next = job.clone();
                if next.get("requestCorrelationId").is_none() {
                    next["requestCorrelationId"] = if job["attempt"] == 0 {
                        job.get("correlationId").cloned().unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                }
                let attempt = integer(&job, "attempt")?;
                if expired && attempt as f64 >= numeric(&job, "maxAttempts")? {
                    next["state"] = json!("dead_lettered");
                    remove(&mut next, "leaseExpiresAt");
                    next["lastError"] = json!({"code":"lease_attempts_exhausted","message":"Worker leases expired through the configured attempt budget."});
                } else {
                    next["state"] = json!("leased");
                    next["attempt"] = json!(
                        attempt
                            .checked_add(1)
                            .filter(|v| *v <= MAX)
                            .ok_or_else(|| Error::external("Invalid durable job attempt."))?
                    );
                    next["leaseExpiresAt"] = json!(timestamp(
                        now.checked_add(i128::from(seconds) * 1000)
                            .ok_or_else(|| Error::external("Invalid time value"))?
                    )?);
                    next["correlationId"] = json!(format!("{worker}:{token}"));
                }
                next["revision"] = json!(increment(&job)?);
                next["updatedAt"] = json!(at);
                match self
                    .store
                    .replace(
                        &job,
                        next.clone(),
                        Condition::Claim {
                            expired,
                            now: timestamp(now)?,
                        },
                    )
                    .await
                {
                    Ok(()) => {
                        if next["state"] == "leased" {
                            return Ok(Some(json!({"job":public_job(next),"leaseToken":token})));
                        }
                    }
                    Err(e) if e.name == "OptimisticConcurrencyError" => {}
                    Err(e) => return Err(e),
                }
            }
            cursor = page.cursor;
            if cursor.is_none() {
                return Ok(None);
            }
        }
    }
    async fn required(&self, id: &str) -> Result<Value> {
        self.store
            .read(id)
            .await?
            .ok_or_else(|| Error::external(format!("Job {id} was not found.")))
    }
    async fn required_lease(&self, id: &str, token: &str) -> Result<Value> {
        let job = self.required(id).await?;
        let now = millis(&(self.clock)()).ok_or_else(|| Error::external("Invalid time value"))?;
        if job["state"] != "leased"
            || token.is_empty()
            || job["correlationId"]
                .as_str()
                .and_then(|s| s.rsplit(':').next())
                != Some(token)
            || !millis_value(&job["leaseExpiresAt"]).is_some_and(|v| v > now)
        {
            return Err(Error::external(format!(
                "Job {id} does not hold this lease."
            )));
        }
        Ok(job)
    }
    async fn update(&self, job: Value, change: Value, condition: Condition) -> Result<Value> {
        let mut next = job.clone();
        next.as_object_mut()
            .ok_or_else(|| Error::external("Invalid durable job record."))?
            .extend(change.as_object().unwrap().clone());
        next["revision"] = json!(increment(&job)?);
        let at = match &condition {
            Condition::Leased { now } => now.clone(),
            _ => (self.clock)(),
        };
        next["updatedAt"] = json!(at);
        remove(&mut next, "leaseExpiresAt");
        self.store.replace(&job, next.clone(), condition).await?;
        Ok(next)
    }
    async fn transition(&self, input: &Value, change: Value) -> Result<()> {
        let job = self
            .required_lease(text(input, "id")?, text(input, "leaseToken")?)
            .await?;
        self.update(
            job,
            change,
            Condition::Leased {
                now: (self.clock)(),
            },
        )
        .await?;
        Ok(())
    }
    pub async fn complete(&self, input: &Value) -> Result<()> {
        self.transition(input, json!({"state":"completed"})).await
    }
    pub async fn dead_letter(&self, input: &Value) -> Result<()> {
        self.transition(
            input,
            json!({"state":"dead_lettered","lastError":input["error"]}),
        )
        .await
    }
    pub async fn retry(&self, input: &Value) -> Result<()> {
        let job = self
            .required_lease(text(input, "id")?, text(input, "leaseToken")?)
            .await?;
        let exhausted = integer(&job, "attempt")? as f64 >= numeric(&job, "maxAttempts")?;
        let mut change = json!({"state":if exhausted {"dead_lettered"} else {"retry_scheduled"},"lastError":input["error"]});
        if !exhausted {
            change["availableAt"] = input["retryAt"].clone();
        }
        let next = self
            .update(
                job,
                change,
                Condition::Leased {
                    now: (self.clock)(),
                },
            )
            .await?;
        if !exhausted {
            self.notify(&next).await?;
        }
        Ok(())
    }
    pub async fn cancel(&self, input: &Value) -> Result<()> {
        let prior = self.required(text(input, "id")?).await?;
        let mut next = prior.clone();
        remove(&mut next, "lastError");
        next["state"] = json!("cancelled");
        if let Some(reason) = input.get("reason").filter(|v| truthy(v)) {
            next["lastError"] = json!({"code":"cancelled","message":reason});
        }
        next["revision"] = json!(increment(&prior)?);
        next["updatedAt"] = json!((self.clock)());
        remove(&mut next, "leaseExpiresAt");
        self.store.replace(&prior, next, Condition::Revision).await
    }
    pub async fn capture_lease(&self, input: &Value) -> Result<ObservedLease<'_, S>> {
        let invalid = || {
            Error::external("The exact current job lease is required in the accepting transaction.")
        };
        let Some(job) = self.store.read(text(input, "id")?).await? else {
            return Err(invalid());
        };
        let token = input["leaseToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        let now = millis(&(self.clock)()).ok_or_else(invalid)?;
        if job["cellId"] != input["cellId"]
            || job["state"] != "leased"
            || job["correlationId"]
                .as_str()
                .and_then(|s| s.rsplit(':').next())
                != Some(token)
            || job["attempt"].as_f64().is_none()
            || job["attempt"].as_f64() != input["attempt"].as_f64()
            || job["leaseExpiresAt"] != input["leaseExpiresAt"]
            || !millis_value(&input["leaseExpiresAt"]).is_some_and(|at| at > now)
        {
            return Err(invalid());
        }
        Ok(ObservedLease {
            store: &self.store,
            record: job,
        })
    }
    pub async fn recover(&self, input: &Value) -> Result<Value> {
        let job = self.required(text(input, "id")?).await?;
        if !matches!(
            job["state"].as_str(),
            Some("retry_scheduled" | "dead_lettered")
        ) {
            return Err(Error {
                name: "JobRecoveryError".into(),
                code: Some("job_not_recoverable".into()),
                message: "Only retry-scheduled or dead-lettered jobs can be recovered.".into(),
            });
        }
        let available = input
            .get("availableAt")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!((self.clock)()));
        let next = self
            .update(
                job,
                json!({"state":"queued","availableAt":available}),
                Condition::Revision,
            )
            .await?;
        self.notify(&next).await?;
        Ok(public_job(next))
    }
}
const MAX: u64 = 9_007_199_254_740_991;
fn safe(v: Option<&Value>) -> Option<u64> {
    v?.as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0. && *n >= 0. && *n <= MAX as f64)
        .map(|n| n as u64)
}
fn numeric(v: &Value, k: &str) -> Result<f64> {
    v[k].as_f64()
        .ok_or_else(|| Error::external("Invalid durable job number."))
}
fn integer(v: &Value, k: &str) -> Result<u64> {
    safe(v.get(k)).ok_or_else(|| Error::external("Invalid durable job integer."))
}
fn increment(v: &Value) -> Result<u64> {
    integer(v, "revision")?
        .checked_add(1)
        .filter(|v| *v <= MAX)
        .ok_or_else(|| Error::external("Invalid durable job revision."))
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .ok_or_else(|| Error::external(format!("A durable job {k} is required.")))
}
fn remove(v: &mut Value, key: &str) {
    if let Some(o) = v.as_object_mut() {
        o.remove(key);
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
fn matches_filter(filter: Option<&Value>, value: &Value) -> bool {
    filter
        .and_then(Value::as_array)
        .is_none_or(|values| values.is_empty() || values.contains(value))
}
pub fn public_job(mut job: Value) -> Value {
    let trace = job.get("requestCorrelationId").cloned().unwrap_or_else(|| {
        if job["attempt"] == 0 {
            job["correlationId"].clone()
        } else {
            Value::Null
        }
    });
    remove(&mut job, "requestCorrelationId");
    if trace.is_string() {
        job["correlationId"] = trace;
    } else {
        remove(&mut job, "correlationId");
    }
    job
}
fn millis_value(v: &Value) -> Option<i128> {
    millis(v.as_str()?)
}
fn millis(s: &str) -> Option<i128> {
    OffsetDateTime::parse(s, &Rfc3339)
        .ok()
        .map(|t| t.unix_timestamp_nanos().div_euclid(1_000_000))
}
fn timestamp(ms: i128) -> Result<String> {
    if !(-8_640_000_000_000_000..=8_640_000_000_000_000).contains(&ms) {
        return Err(Error::external("Invalid time value"));
    }
    let t = OffsetDateTime::from_unix_timestamp_nanos(ms * 1_000_000)
        .map_err(|_| Error::external("Invalid time value"))?;
    let year = t.year();
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    Ok(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    ))
}

/// Factual queue expiry observation. It grants no execution or source authority.
pub fn expired_lease_at(job: &Value, at: &str) -> bool {
    job["state"] == "leased"
        && millis_value(&job["leaseExpiresAt"])
            .zip(millis(at))
            .is_some_and(|(expiry, now)| expiry <= now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_trace_rules_never_publish_the_raw_worker_owner() {
        assert_eq!(
            public_job(json!({"attempt":0,"correlationId":"request"}))["correlationId"],
            "request"
        );
        assert_eq!(
            public_job(json!({"attempt":1,"correlationId":"worker:token"})).get("correlationId"),
            None
        );
        let v = public_job(
            json!({"attempt":3,"correlationId":"worker:token","requestCorrelationId":"original","opaque":[1,2,3]}),
        );
        assert_eq!(v["correlationId"], "original");
        assert_eq!(v.get("requestCorrelationId"), None);
        assert_eq!(v["opaque"], json!([1, 2, 3]));
    }
    #[test]
    fn queued_times_keep_ecmascript_milliseconds_and_extended_iso_years() {
        assert_eq!(timestamp(0).unwrap(), "1970-01-01T00:00:00.000Z");
        assert_eq!(millis("1969-12-31T23:59:59.9999Z"), Some(-1));
        assert_eq!(
            timestamp(253_402_300_800_000).unwrap(),
            "+010000-01-01T00:00:00.000Z"
        );
        assert!(timestamp(8_640_000_000_000_001).is_err());
    }
}
