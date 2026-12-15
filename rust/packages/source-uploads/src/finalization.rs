//! The physical journal is authoritative before any metadata preparation.
//! Recovery must recapture permission and policy after inspecting private bytes.
use super::*;

/// Constructed by a host after current account, membership, safety and quota
/// checks. Never deserialize an observation from a request. The guard must
/// bind the observed home, actor, source, journal, intent and policy revisions.
pub struct Observation<G> {
    pub guard: G,
    pub creator: Value,
    pub file: Value,
    pub access: Value,
    pub grant: Grant,
}

/// A confirmed settlement cannot prove a new reservation. It permits the
/// original file to finish only if the host also accepts current policy.
pub enum Grant {
    Reserved,
    SettledUnderCurrentPolicy(Value),
}

/// Immutable, verified inputs for exactly one ready transition.
/// The caller may inspect the records but cannot issue a commit permit.
pub struct Ready {
    expected: Value,
    file: Value,
    audit: Value,
    journal: Value,
}
impl Ready {
    pub fn expected(&self) -> &Value {
        &self.expected
    }
    pub fn file(&self) -> &Value {
        &self.file
    }
    pub fn audit(&self) -> &Value {
        &self.audit
    }
    pub fn journal(&self) -> &Value {
        &self.journal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Access denied, upload cancelled, or finalization unavailable. The host
    /// must preserve the physical record and settle its positive usage.
    Retained,
    /// An already completed journal requires no second write or audit.
    Completed,
    /// The source, journal and audit committed together.
    Activated,
}

#[allow(async_fn_in_trait)]
pub trait Host {
    type Guard;
    /// Never hold a write transaction during preparation. Return None for a
    /// denied current authority. An unverifiable read must return an error.
    async fn observe(&self, s: &Session<'_>) -> Result<Option<Observation<Self::Guard>>>;
    /// Verify the exact immutable version. Do not silently substitute metadata
    /// or a derived image. Return the verified checksumSha256, sizeBytes and
    /// optional metadata. Any derivative effects need separate durable owners.
    async fn prepare(&self, s: &Session<'_>, file: &Value) -> Result<Value>;
    /// Compare all facts in guard, including current admin/Creator authority.
    /// Update the journal and source and append the audit atomically. An
    /// unknown outcome must be resolved by a new journal read, never by
    /// repeating the operation on the same guard.
    async fn accept(&self, s: &Session<'_>, guard: Self::Guard, change: &Ready) -> Result<()>;
}

fn access<G>(s: &Session<'_>, o: &Observation<G>) -> Result<Option<&'static str>> {
    let scope = s.scope();
    let actor = text(&s.value()["actorId"])?;
    let creator = &o.creator;
    let a = &o.access;
    if creator["id"] != scope.creator
        || creator["instanceId"] != scope.instance
        || creator["homeCellId"] != scope.cell
        || creator["dataHomeRegion"] != scope.region
        || creator["routingRevision"] != s.record()["routingRevision"]
        || creator["dataHomeAssignedAt"] != s.record()["dataHomeAssignedAt"]
        || o.file
            .get("tenantId")
            .is_some_and(|tenant| *tenant != scope.tenant)
    {
        return Err(Error::Scope);
    }
    s.verify_file(&o.file)?;
    if o.file["uploadState"] == "cancelled" || !o.file["cancellation"].is_null() {
        return Ok(None);
    }
    if !matches!(text(&o.file["uploadState"])?, "pending" | "ready") {
        return Err(Error::Conflict);
    }
    let Some(role) = source_role(scope, actor, creator, a)? else {
        return Ok(None);
    };
    let intent = s.durable_intent()?;
    if let Grant::SettledUnderCurrentPolicy(row) = &o.grant
        && !intent.acknowledged(row)?
    {
        return Err(Error::AccountingPending);
    }
    Ok(Some(role))
}

pub(super) fn source_role(
    scope: Scope<'_>,
    actor: &str,
    creator: &Value,
    a: &Value,
) -> Result<Option<&'static str>> {
    if a["actorUserId"] != actor || !a["isAdmin"].is_boolean() {
        return Err(Error::Scope);
    }
    if let Some(role) = a.get("expectedRole").filter(|r| !r.is_null()) {
        if role["userId"] != actor
            || !role["role"].is_string()
            || natural(&role["revision"])? == 0
            || (a["isAdmin"] == true && role["role"] != "admin")
        {
            return Err(Error::Scope);
        }
        text(&role["updatedAt"])?;
        text(&role["updatedByUserId"])?;
    }
    let role = if a["isAdmin"] == true {
        "admin"
    } else {
        let owner = a["expectedOwner"] == *creator && creator["subjectId"] == actor;
        let m = &a["expectedMember"];
        let member = m["creatorId"] == scope.creator
            && m["userId"] == actor
            && m["active"] != false
            && matches!(
                m["role"].as_str(),
                Some("owner" | "admin" | "manager" | "editor")
            );
        if !owner && !member {
            return Ok(None);
        }
        "creator"
    };
    Ok(Some(role))
}
fn metadata<'a>(s: &Session<'_>, file: &Value, prepared: &'a Value) -> Result<Option<&'a Value>> {
    let obj = &s.value()["completedObject"];
    if prepared["sizeBytes"] != obj["byteLength"]
        || prepared["checksumSha256"] != obj["checksum"]
        || prepared.as_object().is_none_or(|p| {
            p.keys()
                .any(|k| !matches!(k.as_str(), "sizeBytes" | "checksumSha256" | "metadata"))
        })
    {
        return Err(Error::Conflict);
    }
    let extra = prepared.get("metadata");
    if extra.is_some_and(|v| {
        v.as_object()
            .is_none_or(|m| m.values().any(|v| v.is_object() || v.is_array()))
    }) {
        return Err(Error::InvalidRecord);
    }
    if let Some(prior) = file.get("metadata").filter(|v| !v.is_null()) {
        for (key, value) in prior.as_object().ok_or(Error::InvalidRecord)? {
            if extra.and_then(|m| m.get(key)) != Some(value) {
                return Err(Error::Conflict);
            }
        }
    }
    Ok(extra)
}

/// Finish an already journalled version. Never performs an implicit retry.
pub async fn finalize(
    host: &impl Host,
    s: &Session<'_>,
    clock: impl Fn() -> i64,
) -> Result<Outcome> {
    match s.phase() {
        Phase::Completed => return Ok(Outcome::Completed),
        Phase::Retained if s.value().get("removal").is_none() => {}
        Phase::Retained => return Ok(Outcome::Retained),
        _ => return Err(Error::Conflict),
    }
    let file = {
        let Some(first) = host.observe(s).await? else {
            return Ok(Outcome::Retained);
        };
        if access(s, &first)?.is_none() {
            return Ok(Outcome::Retained);
        }
        first.file
    };
    let prepared = host.prepare(s, &file).await?;
    let extra = metadata(s, &file, &prepared)?;
    let Some(current) = host.observe(s).await? else {
        return Ok(Outcome::Retained);
    };
    let Some(role) = access(s, &current)? else {
        return Ok(Outcome::Retained);
    };
    if current.file != file {
        return Err(Error::Conflict);
    }
    let mut updated = file.clone();
    let revision = match file.get("revision") {
        None => 0,
        Some(n) => natural(n)?,
    };
    if revision >= 9_007_199_254_740_991 {
        return Err(Error::InvalidRecord);
    }
    if let Some(extra) = extra {
        updated["metadata"] = extra.clone();
    }
    let receipt = &s.value()["completedObject"];
    let at = iso(clock())?;
    updated["updatedAt"] = json!(at);
    updated["revision"] = json!(revision + 1);
    updated["uploadState"] = json!("ready");
    updated["checksumSha256"] = receipt["checksum"].clone();
    let mut journal = s.value().clone();
    journal["phase"] = json!("completed");
    let audit_id = format!(
        "source-completed-{}",
        evidence(&json!([s.record()["id"], receipt["versionId"]]))
    );
    let audit = json!({"auditId":audit_id,"actorUserId":s.value()["actorId"],"actorRole":role,"action":"source_file.upload.completed",
        "createdAt":at,"detail":{"fileId":s.file_id(),"creatorId":s.scope().creator,"revision":revision+1,"uploadState":"ready","objectVersion":receipt["versionId"]}});
    let change = Ready {
        expected: file,
        file: updated,
        audit,
        journal,
    };
    host.accept(s, current.guard, &change).await?;
    Ok(Outcome::Activated)
}
