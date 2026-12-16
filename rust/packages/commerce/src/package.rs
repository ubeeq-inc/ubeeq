//! Lease-fenced fulfillment for an existing Commerce package job.
//! The host supplies private storage and current content policy. The job
//! authorizes preparation only. Customer delivery needs a separate grant.
use super::{
    Error, Result, Sha256, Transaction, V, array, base, delivery, extend, json, key,
    member::Repository, same, stamp, string,
};
use std::io::{Read, Seek, Write};
use time::OffsetDateTime;

mod archive;
pub(crate) use archive::add_size;

pub trait Host {
    type Guard;
    /// Private, empty, seekable scratch space, discarded on every exit.
    type Spool: Read + Write + Seek;

    /// Hold the creator's storage lock across both environments. Repository
    /// commits under this guard must be fenced against lock expiry.
    fn lock(&mut self, job: &V) -> Result<Self::Guard>;
    /// Total creator capacity in bytes, including existing reservations.
    fn limit(&self) -> Result<u64>;
    /// Recheck creator and source policy against current authoritative data.
    fn check(&mut self, job: &V, sources: &[V]) -> Result<()>;
    fn spool(&mut self) -> Result<Self::Spool>;
    /// Check current rights and stream only the requested immutable private version.
    fn copy_source(&mut self, asset: &V, target: &mut dyn Write) -> Result<()>;
    /// Reconcile the deterministic key first. Create conditionally if absent.
    /// Only return the immutable version of matching bytes, digest and media type.
    /// Never replace an existing object or retry an ambiguous write blindly.
    fn put_once(&mut self, object: &V, bytes: Self::Spool) -> Result<String>;
}

enum Failure {
    Content,
    Read,
    Format,
    Capacity,
    Delivery,
}

impl Failure {
    fn source(e: Error) -> Self {
        match e {
            Error::Storage | Error::AccountUnavailable => Self::Delivery,
            _ => Self::Read,
        }
    }
    fn code(&self) -> &'static str {
        match self {
            Self::Content => "package_content_unavailable",
            Self::Read => "content_unavailable",
            Self::Format => "package_format_limit",
            Self::Capacity => "creator_storage_limit",
            Self::Delivery => "delivery_failed",
        }
    }
}

fn segment(value: &V) -> Result<&str> {
    string(value)
        .ok()
        .filter(|v| {
            !matches!(*v, "." | "..")
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_:-.".contains(&b))
        })
        .ok_or(Error::ForeignScope)
}

/// Never use an arbitrary reference as either the archive key or an update target.
fn validate_job(job: &V) -> Result<()> {
    segment(&job["deploymentId"])?;
    segment(&job["ownerId"])?;
    if !matches!(job["environment"].as_str(), Some("live" | "sandbox"))
        || job["id"]
            != key(json!([
                "job",
                job["deploymentId"],
                job["ownerId"],
                job["environment"],
                "package",
                string(&job["referenceId"])?
            ]))
    {
        return Err(Error::ForeignScope);
    }
    Ok(())
}

#[derive(PartialEq)]
struct Plan {
    pack: V,
    output: V,
    offer: V,
    files: Vec<V>,
    size: u64,
}

enum Next {
    Build(Box<Plan>),
    Failed(Failure),
    Done,
}

fn targets(tx: &impl Transaction, job: &V) -> Result<Option<(V, V)>> {
    let id = string(&job["referenceId"])?;
    let Some(pack) = tx.get("package", id)? else {
        return Ok(None);
    };
    if pack["id"] != id
        || pack["assetId"] != id
        || !same(job, &pack)
        || key(json!(["package", string(&pack["offerVersionId"])?])) != id
    {
        return Err(Error::ForeignScope);
    }
    let output = tx.get("asset", id)?.ok_or(Error::InvalidAsset)?;
    if !same(job, &output)
        || output["id"] != id
        || output["contentType"] != "application/zip"
        || output["publicPreview"] != false
        || output["uploadPending"] == true
    {
        return Err(Error::ForeignScope);
    }
    Ok(Some((pack, output)))
}

fn inspect(tx: &impl Transaction, job: &V, limit: u64, now: OffsetDateTime) -> Result<Next> {
    delivery::current(tx, job, now)?;
    let Some((pack, output)) = targets(tx, job)? else {
        return Ok(Next::Done);
    };
    let version = string(&pack["offerVersionId"])?;
    let Some(offer) = tx.get("offer", version)? else {
        return Ok(Next::Done);
    };
    if offer["id"] != version || !same(job, &offer) {
        return Err(Error::ForeignScope);
    }
    if pack["state"] == "ready" {
        return Ok(Next::Done);
    }
    // Never rewrite a previously delivered object, including one withdrawn
    // because a source was disabled. Availability recovery owns that path.
    if !matches!(pack["state"].as_str(), Some("preparing" | "unavailable"))
        || !matches!(output["state"].as_str(), Some("preparing" | "unavailable"))
        || output["objectId"] != ""
    {
        return Err(Error::StaleRevision);
    }
    string(&offer["title"])?;
    let ids = array(&offer["files"])?;
    if ids.len() > u16::MAX as usize {
        return Ok(Next::Failed(Failure::Format));
    }
    let mut files = Vec::with_capacity(ids.len());
    let mut unique = std::collections::BTreeSet::new();
    let mut size = 22;
    for id in ids {
        let Some(asset) = tx.get("asset", string(id)?)? else {
            return Ok(Next::Failed(Failure::Content));
        };
        if !same(job, &asset)
            || asset["id"] != *id
            || asset["publicPreview"] != false
            || asset["state"] != "available"
            || asset["uploadPending"] == true
            || !asset["objectId"].as_str().is_some_and(|s| !s.is_empty())
        {
            return Ok(Next::Failed(Failure::Content));
        }
        if !unique.insert(id.as_str().ok_or(Error::InvalidRecord)?) {
            return Ok(Next::Failed(Failure::Content));
        }
        let (Ok(filename), Some(bytes)) = (archive::name(&asset), asset["byteLength"].as_u64())
        else {
            return Ok(Next::Failed(Failure::Format));
        };
        let Ok(next_size) = add_size(size, bytes, filename.len()) else {
            return Ok(Next::Failed(Failure::Format));
        };
        size = next_size;
        files.push(asset);
    }
    // Charge both live and sandbox, including unavailable or in-flight assets.
    // Replacing our own reservation at the same digest costs no extra bytes.
    let mut required = size;
    for row in tx.list("asset")? {
        if row["ownerId"] == job["ownerId"] && row["id"] != output["id"] {
            required = required
                .checked_add(row["byteLength"].as_u64().ok_or(Error::InvalidRecord)?)
                .ok_or(Error::InvalidRecord)?;
        }
    }
    if required > limit {
        return Ok(Next::Failed(Failure::Capacity));
    }
    Ok(Next::Build(Box::new(Plan {
        pack,
        output,
        offer,
        files,
        size,
    })))
}

fn fail(tx: &impl Transaction, job: &V, failure: Failure, at: OffsetDateTime) -> Result<()> {
    delivery::current(tx, job, at)?;
    if let Some((mut pack, mut output)) = targets(tx, job)?
        && pack["state"] != "ready"
        && output["objectId"] == ""
    {
        pack["state"] = json!("unavailable");
        output["state"] = json!("unavailable");
        tx.update("package", &pack)?;
        tx.update("asset", &output)?;
    }
    delivery::finish(tx, job, at, Some(failure.code()))
}

fn unchanged(
    tx: &impl Transaction,
    job: &V,
    before: &Plan,
    limit: u64,
    at: OffsetDateTime,
) -> Result<()> {
    match inspect(tx, job, limit, at)? {
        Next::Build(current) if *current == *before => Ok(()),
        _ => Err(Error::StaleRevision),
    }
}

fn reserve(tx: &impl Transaction, plan: &Plan, checksum: &str) -> Result<V> {
    let mut output = plan.output.clone();
    if output["byteLength"] == 0 && output["checksum"] == "0".repeat(64) {
        output["byteLength"] = json!(plan.size);
        output["checksum"] = json!(checksum);
        tx.update("asset", &output)?;
    } else if output["byteLength"] != plan.size || output["checksum"] != checksum {
        // An earlier attempt could have stored these bytes. Never release
        // that reservation or substitute a different archive for it.
        return Err(Error::StaleRevision);
    }
    Ok(output)
}

fn fail_plan(
    tx: &impl Transaction,
    job: &V,
    plan: &Plan,
    failure: Failure,
    at: OffsetDateTime,
) -> Result<()> {
    // A late error must not undo a newer reservation, withdrawal or repair.
    let Some((pack, output)) = targets(tx, job)? else {
        return Err(Error::StaleRevision);
    };
    if pack != plan.pack || output != plan.output {
        return Err(Error::StaleRevision);
    }
    fail(tx, job, failure, at)
}

fn process(
    repo: &mut impl Repository,
    host: &mut impl Host,
    job: &V,
    now: impl Fn() -> OffsetDateTime,
) -> Result<()> {
    let _guard = host.lock(job)?;
    let limit = host.limit()?;
    let Some(mut plan) = repo.transaction(|tx| {
        let at = now();
        match inspect(tx, job, limit, at)? {
            Next::Build(plan) => return Ok(Some(*plan)),
            Next::Done => delivery::finish(tx, job, at, None)?,
            Next::Failed(e) => fail(tx, job, e, at)?,
        }
        Ok(None)
    })?
    else {
        return Ok(());
    };

    let built = host
        .check(job, &plan.files)
        .map_err(Failure::source)
        .and_then(|()| archive::build(host, &plan.files, plan.size));
    let (bytes, checksum) = match built {
        Ok(value) => value,
        Err(e) => return repo.transaction(|tx| fail_plan(tx, job, &plan, e, now())),
    };
    let tenant = segment(&job["deploymentId"])?;
    let owner = segment(&job["ownerId"])?;
    let id = string(&job["referenceId"])?;
    let mut object = json!({
        "bucket":tenant, "key":format!("cells/{tenant}/creators/{owner}/uploads/commerce-package-{id}"),
        "versionId":id, "scope":"private","contentType":"application/zip",
        "byteLength":plan.size,"checksum":checksum,
    });
    if let Err(e) = host.check(job, &plan.files) {
        return repo.transaction(|tx| fail_plan(tx, job, &plan, Failure::source(e), now()));
    }
    let limit = host.limit()?;
    plan.output = repo.transaction(|tx| {
        unchanged(tx, job, &plan, limit, now())?;
        reserve(tx, &plan, &checksum)
    })?;
    let version = match host.put_once(&object, bytes) {
        Ok(v)
            if !v.is_empty()
                && v != "null"
                && v.trim() == v
                && !v.chars().any(char::is_control) =>
        {
            v
        }
        _ => return repo.transaction(|tx| fail_plan(tx, job, &plan, Failure::Delivery, now())),
    };
    object["versionId"] = json!(version);
    if let Err(e) = host.check(job, &plan.files) {
        return repo.transaction(|tx| fail_plan(tx, job, &plan, Failure::source(e), now()));
    }
    let limit = host.limit()?;
    repo.transaction(|tx| {
        let at = now();
        unchanged(tx, job, &plan, limit, at)?;
        let asset = extend(base(job,id,&stamp(at)?),json!({
            "label":format!("{}.zip",string(&plan.offer["title"])?),
            "contentType":"application/zip","objectId":object.to_string(),
            "byteLength":plan.size,"checksum":checksum,"state":"available","publicPreview":false,
        }));
        let mut pack = plan.pack;
        pack["state"] = json!("ready");
        tx.update("asset",&asset)?;
        tx.update("package",&pack)?;
        delivery::finish(tx,job,at,None)
    })
}

/// Claim at most one due package. Errors from storage fencing or a lost
/// commit leave the claim recoverable by lease expiry. Failed preparation
/// uses the same backoff and daily creator notice as other delivery jobs.
pub fn run_next(
    repo: &mut impl Repository,
    host: &mut impl Host,
    worker: &str,
    now: impl Fn() -> OffsetDateTime,
) -> Result<Option<String>> {
    let Some(job) = repo.transaction(|tx| {
        let job = delivery::claim(tx, worker, now(), |j| j["kind"] == "package")?;
        if let Some(row) = &job {
            validate_job(row)?;
        }
        Ok(job)
    })?
    else {
        return Ok(None);
    };
    process(repo, host, &job, now)?;
    Ok(Some(string(&job["id"])?.to_owned()))
}
