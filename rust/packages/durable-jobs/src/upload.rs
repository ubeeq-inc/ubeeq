//! Recover a completed private upload whose processing job was not acknowledged.
//! This module plans one conditional write. The caller supplies the original
//! rows, checks current authority, commits the plan and only then wakes a worker.
use super::{Error, MAX, Result, job_id, millis, queued, timestamp, wakeup};
use serde_json::{Value, json};

pub const NAMESPACE: &str = "runtime-upload";

/// Trusted host routing, never taken from a queue message.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub instance: &'a str,
    pub cell: &'a str,
    pub region: &'a str,
}

fn conflict() -> Error {
    Error::external("The completed upload requires reconciliation.")
}

fn required<'a>(row: &'a Value, name: &str) -> Result<&'a str> {
    row[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(conflict)
}

fn instant(at: &str) -> bool {
    millis(at)
        .and_then(|ms| timestamp(ms).ok())
        .is_some_and(|s| s == at)
}

fn segment(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn digest(mut input: Value) -> String {
    input.sort_all_objects();
    super::sha256_hex(input.to_string().as_bytes())
}

/// Original upload keys predate the generic host-record identity.
pub fn record_id(instance: &str, upload_id: &str) -> String {
    format!("upload-{}", digest(json!([instance, NAMESPACE, upload_id])))
}

fn validate_objects(scope: Scope<'_>, v: &Value, asset: &Value) -> Result<()> {
    let id = required(v, "uploadId")?;
    let creator = required(v, "creatorId")?;
    let provider = &v["provider"];
    let expected = &v["expected"];
    let mime = required(expected, "mimeType")?;
    let size = expected["byteLength"]
        .as_u64()
        .filter(|n| *n <= MAX)
        .ok_or_else(conflict)?;
    let checksum = required(&v["completion"], "checksum")?;
    let stored = &v["completedObject"];
    let key = format!("cells/{}/creators/{creator}/uploads/{id}", scope.cell);
    let expiry = required(v, "expiresAt")?;
    required(provider, "uploadId")?;
    if !segment(id)
        || !segment(creator)
        || !segment(scope.cell)
        || !instant(expiry)
        || provider["expiresAt"] != expiry
        || !instant(required(v, "completedAt")?)
        || checksum.len() != 64
        || !checksum
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || v["completion"]["byteLength"] != size
        || expected.get("checksum").is_some_and(|s| s != checksum)
        || v["object"]["bucket"] != scope.cell
        || provider["object"]["bucket"] != required(stored, "bucket")?
        || stored["checksum"] != checksum
        || asset["checksum"] != checksum
        || asset["mimeType"] != mime
        || asset["storage"] != *stored
        || asset["objectVersion"] != required(stored, "versionId")?
        || asset["uploadId"] != id
    {
        return Err(conflict());
    }
    for object in [&v["object"], &provider["object"], stored] {
        if object["scope"] != "private"
            || object["key"] != key
            || object["contentType"] != mime
            || object["byteLength"] != size
        {
            return Err(conflict());
        }
    }
    if [&v["object"], &provider["object"]]
        .iter()
        .any(|obj| obj.get("checksum") != expected.get("checksum"))
    {
        return Err(conflict());
    }
    if let Some(accounting) = v.get("accounting") {
        let key = format!("upload-original:{}", digest(json!([scope.instance, id])));
        if accounting["state"] != "reserved"
            || accounting["key"] != key
            || !instant(required(stored, "writtenAt")?)
        {
            return Err(conflict());
        }
    }
    Ok(())
}

/// Original records are borrowed until the host has chosen the matching job.
pub struct Pending<'a> {
    row: &'a Value,
    asset: &'a Value,
    input: Value,
    id: String,
}

/// Atomically replace the original upload and, only on new admission,
/// create the job under an absence condition. Otherwise guard the exact
/// existing job. Both paths must also guard the original asset and authority.
pub struct Handoff {
    pub upload: Value,
    pub create: Option<Value>,
}

impl Handoff {
    /// Send only after a successful commit. A replay never issues a new wakeup.
    pub fn notification(&self) -> Option<Value> {
        self.create.as_ref().map(wakeup)
    }
}

impl<'a> Pending<'a> {
    pub fn inspect(scope: Scope<'_>, row: &'a Value, asset: &'a Value) -> Result<Self> {
        let v = &row["value"];
        let creator = required(v, "creatorId")?;
        let work = required(v, "workId")?;
        let upload = required(v, "uploadId")?;
        let id = required(v, "assetId")?;
        required(v, "actorId")?;
        if scope.instance.trim().is_empty()
            || scope.region.trim().is_empty()
            || row["namespace"] != NAMESPACE
            || row["instanceId"] != scope.instance
            || row["homeCellId"] != scope.cell
            || row["dataHomeRegion"] != scope.region
            || row["scopeId"] != creator
            || row["key"] != upload
            || row["id"] != record_id(scope.instance, upload)
            || v["schemaVersion"] != 1
            || v["phase"] != "completed"
            || v["queueState"] != "pending"
            || v.get("jobId").is_some()
            || v["requestHash"] != digest(json!([work, creator, v["expected"]]))
            || id != format!("asset-{}", digest(json!([scope.instance, upload])))
            || asset["id"] != id
            || asset["creatorId"] != creator
            || asset["workId"] != work
            || !row["routingRevision"]
                .as_u64()
                .is_some_and(|n| (1..=MAX).contains(&n))
            || !instant(required(row, "dataHomeAssignedAt")?)
            || [
                "instanceId",
                "homeCellId",
                "dataHomeRegion",
                "dataHomeAssignedAt",
                "routingRevision",
            ]
            .iter()
            .any(|&key| asset[key] != row[key])
        {
            return Err(conflict());
        }
        validate_objects(scope, v, asset)?;
        let key = format!("asset-process:{id}:{}", required(asset, "objectVersion")?);
        let mut input = json!({"cellId":scope.cell,"type":"asset.process","payload":{"assetId":id},"idempotencyKey":key,"maxAttempts":3});
        if v.get("correlationId").is_some() {
            input["correlationId"] = json!(required(v, "correlationId")?);
        }
        Ok(Self {
            row,
            asset,
            id: job_id(&input)?,
            input,
        })
    }

    pub fn job_id(&self) -> &str {
        &self.id
    }

    pub fn plan(&self, existing: Option<&Value>, at: &str) -> Result<Handoff> {
        let revision = self.row["revision"]
            .as_u64()
            .filter(|n| (1..MAX).contains(n))
            .ok_or_else(conflict)?;
        if !instant(at) {
            return Err(conflict());
        }
        let create = if let Some(job) = existing {
            if job["id"] != self.id
                || ["cellId", "type", "payload", "idempotencyKey"]
                    .iter()
                    .any(|&key| job[key] != self.input[key])
                || job
                    .get("instanceId")
                    .is_some_and(|v| v != &self.row["instanceId"])
                || job
                    .get("creatorId")
                    .is_some_and(|v| v != &self.row["scopeId"])
                || job
                    .get("dataHomeRegion")
                    .is_some_and(|v| v != &self.row["dataHomeRegion"])
                || !matches!(
                    job["state"].as_str(),
                    Some(
                        "queued"
                            | "leased"
                            | "retry_scheduled"
                            | "completed"
                            | "dead_lettered"
                            | "cancelled"
                    )
                )
            {
                return Err(conflict());
            }
            None
        } else {
            // A missing record is not proof that processed bytes disappeared.
            if self.asset["status"] != "pending" {
                return Err(conflict());
            }
            Some(queued(&self.input, &self.id, json!(at), at.to_owned())?)
        };
        let mut upload = self.row.clone();
        upload["revision"] = json!(revision + 1);
        upload["updatedAt"] = json!(at);
        upload["value"]["queueState"] = json!("queued");
        upload["value"]["jobId"] = json!(self.id);
        Ok(Handoff { upload, create })
    }
}
