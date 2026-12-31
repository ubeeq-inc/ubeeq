//! Recovery of accounted uploads after their write window expires.
//!
//! Persist closing before contacting storage. Only a verified terminal
//! observation can settle the original bytes or close a reservation.
use super::{MAX, Scope, conflict, digest, instant, required, validate_claim, validate_stored};
use crate::{Result, millis};
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

pub const CLOSURE: &str = "runtime-storage-closure";
const USAGE: &str = "runtime-usage-settlement";
const OPERATION: &str = "upload.original";

fn next(row: &Value, at: &str) -> Result<Value> {
    if !instant(at) {
        return Err(conflict());
    }
    let revision = row["revision"]
        .as_u64()
        .filter(|n| (1..MAX).contains(n))
        .ok_or_else(conflict)?;
    let mut updated = row.clone();
    updated["revision"] = json!(revision + 1);
    updated["updatedAt"] = json!(at);
    Ok(updated)
}

fn check(scope: Scope<'_>, row: &Value) -> Result<()> {
    validate_claim(scope, row)?;
    let v = &row["value"];
    if v.get("accounting").is_none()
        || v.get("completedObject").is_some()
        || v.get("usageIntentId").is_some()
        || v.get("completedAt").is_some()
    {
        return Err(conflict());
    }
    match required(v, "phase")? {
        "issued" if v.get("provider").is_none() => return Err(conflict()),
        "prepared" if v.get("provider").is_some() => return Err(conflict()),
        "closing" | "sealed" if !instant(required(v, "closingAt")?) => return Err(conflict()),
        "prepared" | "issued" if v.get("closingAt").is_some() => return Err(conflict()),
        "prepared" | "issued" | "closing" | "sealed" => {}
        _ => return Err(conflict()),
    }
    if v["phase"] == "sealed" {
        if v["queueState"] != "none" {
            return Err(conflict());
        }
    } else if v["queueState"] != "pending"
        || v.get("closureIntentId").is_some()
        || v.get("seal").is_some()
    {
        return Err(conflict());
    }
    if v.get("provider").is_none() && v.get("completion").is_some() {
        return Err(conflict());
    }
    Ok(())
}

/// Returns an update only when a new close is due. The caller must first
/// guard the prior record and persist this transition. Resume an existing
/// closing record in place, including a close started by an earlier writer.
pub fn begin(scope: Scope<'_>, row: &Value, at: &str) -> Result<Option<Value>> {
    check(scope, row)?;
    let v = &row["value"];
    if !instant(at) {
        return Err(conflict());
    }
    if v["phase"] == "closing"
        || v["phase"] == "sealed"
        || millis(required(v, "expiresAt")?) > millis(at)
    {
        return Ok(None);
    }
    let mut update = next(row, at)?;
    update["value"]["phase"] = json!("closing");
    update["value"]["closingAt"] = json!(at);
    Ok(Some(update))
}

/// Re-open the persisted closing record before asking the original adapter
/// for a seal. Never use capabilities supplied by a queue or an HTTP request.
pub struct Closing<'a> {
    row: &'a Value,
}

impl<'a> Closing<'a> {
    pub fn read(scope: Scope<'_>, row: &'a Value) -> Result<Self> {
        check(scope, row)?;
        if row["value"]["phase"] != "closing" {
            return Err(conflict());
        }
        Ok(Self { row })
    }

    /// Absence means the service never released a write capability. When
    /// present, bind the opaque capability to this exact object before use.
    pub fn provider(&self) -> Option<&Value> {
        self.row["value"].get("provider")
    }

    /// A trusted storage adapter must return a seal for an issued write.
    /// A missing response is never proof of non-delivery.
    pub fn seal(&self, observed: Option<&Value>, at: &str) -> Result<Sealed> {
        let proof = match (self.provider(), observed) {
            (None, None) => never_issued(self.row),
            (Some(_), Some(value)) => value.clone(),
            _ => return Err(conflict()),
        };
        let mut upload = next(self.row, at)?;
        let closure = closure_intent(self.row, &proof, at)?;
        let fields = &mut upload["value"];
        fields["phase"] = json!("sealed");
        fields["seal"] = proof;
        fields["queueState"] = json!("none");
        fields["closureIntentId"] = closure["id"].clone();
        Ok(Sealed { upload, closure })
    }
}

/// Commit both records together. Close quota only after this proof is durable.
pub struct Sealed {
    pub upload: Value,
    pub closure: Value,
}

fn never_issued(row: &Value) -> Value {
    let at = &row["value"]["closingAt"];
    json!({"state":"sealed","proofId":digest(json!([row["id"],"never-issued",at])),"closedAt":at})
}

fn record(row: &Value, id: &str, at: &str) -> Value {
    json!({"id":id,"instanceId":row["instanceId"],"homeCellId":row["homeCellId"],
        "dataHomeRegion":row["dataHomeRegion"],"dataHomeAssignedAt":row["dataHomeAssignedAt"],
        "routingRevision":row["routingRevision"],"revision":1,"createdAt":at,"updatedAt":at})
}

pub fn closure_id(instance: &str, creator: &str, key: &str) -> String {
    format!(
        "storage-close-{}",
        digest(json!([CLOSURE, instance, creator, key]))
    )
}

fn effect(row: &Value, ns: &str, id: &str, at: &str, input: Value, fingerprint: Value) -> Value {
    let mut out = record(row, id, at);
    out["namespace"] = json!(ns);
    out["scopeId"] = input["creatorId"].clone();
    out["key"] = input["idempotencyKey"].clone();
    out["value"] = json!({"state":"pending","fingerprint":fingerprint.to_string(),"input":input});
    out
}

fn closure_intent(row: &Value, proof: &Value, at: &str) -> Result<Value> {
    let v = &row["value"];
    let creator = required(v, "creatorId")?;
    let key = required(&v["accounting"], "key")?;
    let bytes = &v["expected"]["byteLength"];
    let proof_id = required(proof, "proofId")?;
    let observed = required(proof, "closedAt")?;
    if proof["state"] != "sealed"
        || proof_id.encode_utf16().count() > 200
        || !instant(observed)
        || proof.get("object").is_some()
    {
        return Err(conflict());
    }
    if let Some(provider) = v.get("provider") {
        if let Some(fence) = proof.get("retainedFence") {
            let version = required(fence, "versionId")?;
            if version == "null"
                || fence["bucket"] != provider["object"]["bucket"]
                || fence["key"] != provider["object"]["key"]
                || fence["byteLength"] != 0
                || fence["scope"] != "private"
                || fence["writtenAt"] != observed
            {
                return Err(conflict());
            }
        }
    } else if proof != &never_issued(row) {
        return Err(conflict());
    }
    let id = closure_id(required(row, "instanceId")?, creator, key);
    Ok(effect(
        row,
        CLOSURE,
        &id,
        at,
        json!({"creatorId":creator,"operation":OPERATION,"idempotencyKey":key,"reservedBytes":bytes,"proofId":proof_id,"observedAt":observed}),
        json!([creator, OPERATION, key, bytes, proof_id, observed]),
    ))
}

/// Verify both sides of a previously committed close. Return the original
/// request while pending. Acknowledging a replay must preserve all evidence.
pub fn pending_closure<'a>(
    scope: Scope<'_>,
    row: &Value,
    closure: &'a Value,
) -> Result<Option<&'a Value>> {
    check(scope, row)?;
    let v = &row["value"];
    if v["phase"] != "sealed" {
        return Err(conflict());
    }
    let expected = closure_intent(row, &v["seal"], required(row, "updatedAt")?)?;
    if v["closureIntentId"] != expected["id"]
        || [
            "id",
            "namespace",
            "scopeId",
            "key",
            "instanceId",
            "homeCellId",
            "dataHomeRegion",
            "dataHomeAssignedAt",
            "routingRevision",
        ]
        .iter()
        .any(|&k| closure[k] != expected[k])
        || closure["value"]["input"] != expected["value"]["input"]
        || closure["value"]["fingerprint"] != expected["value"]["fingerprint"]
    {
        return Err(conflict());
    }
    match closure["value"]["state"].as_str() {
        Some("pending") => Ok(Some(&closure["value"]["input"])),
        Some("closed") => Ok(None),
        _ => Err(conflict()),
    }
}

/// Each variant is one transaction. Guard the exact closing upload, current
/// authority and Work (including confirmed absence). Never overwrite a
/// conflicting asset or intent. Reload after any uncertain acknowledgment.
pub enum Recovery {
    /// Save completion facts before attempting to adopt the original.
    /// Read the committed upload and call recover again.
    Completing { upload: Value },
    /// The asset is now ready for the separate processing handoff.
    Completed {
        upload: Value,
        usage: Value,
        asset: Value,
        evidence: Value,
        audit: Value,
    },
    /// Account for real bytes without making them available to processing.
    Retained { upload: Value, usage: Value },
}

fn usage_intent(row: &Value, object: &Value, at: &str) -> Result<Value> {
    let v = &row["value"];
    let creator = required(v, "creatorId")?;
    let key = required(&v["accounting"], "key")?;
    let observed = required(object, "writtenAt")?;
    let bytes = &object["byteLength"];
    let id = digest(json!([row["instanceId"], USAGE, creator, key]));
    Ok(effect(
        row,
        USAGE,
        &id,
        at,
        json!({"creatorId":creator,"operation":OPERATION,"idempotencyKey":key,"storageBytesDelta":bytes,"observedAt":observed}),
        json!([creator, OPERATION, key, 0, bytes, 0, observed]),
    ))
}

impl Closing<'_> {
    /// Accept only trusted, immutable storage evidence. Pass None for a
    /// verified missing Work, never for a failed or incomplete read.
    pub fn recover(&self, observed: &Value, work: Option<&Value>, at: &str) -> Result<Recovery> {
        let row = self.row;
        let v = &row["value"];
        let object = &observed["object"];
        if self.provider().is_none()
            || observed["state"] != "completed"
            || ["proofId", "retainedFence", "closedAt"]
                .iter()
                .any(|&k| observed.get(k).is_some())
            || object["versionId"] == "null"
        {
            return Err(conflict());
        }
        validate_stored(v, object)?;
        let completion = json!({"checksum":object["checksum"],"byteLength":object["byteLength"]});
        let writable = work.is_some_and(|w| {
            w["id"] == v["workId"]
                && w["creatorId"] == v["creatorId"]
                && ["instanceId", "homeCellId", "dataHomeRegion"]
                    .iter()
                    .all(|&field| w[field] == row[field])
                && matches!(
                    w["status"].as_str(),
                    Some("draft" | "ready" | "published" | "archived")
                )
        });
        let mut upload = next(row, at)?;
        if writable && v.get("completion").is_none() {
            upload["value"]["completion"] = completion;
            return Ok(Recovery::Completing { upload });
        }

        let usage = usage_intent(row, object, at)?;
        let fields = &mut upload["value"];
        fields["completedObject"] = object.clone();
        fields["usageIntentId"] = usage["id"].clone();
        if !writable || v["completion"] != completion {
            fields["phase"] = json!("retained");
            fields["queueState"] = json!("none");
            fields["seal"] = observed.clone();
            return Ok(Recovery::Retained { upload, usage });
        }
        fields["phase"] = json!("completed");
        fields["completedAt"] = json!(at);
        let id = required(v, "assetId")?;
        let upload_id = required(v, "uploadId")?;
        let mut asset = record(row, id, at);
        for field in ["creatorId", "workId", "uploadId"] {
            asset[field] = v[field].clone()
        }
        asset["mimeType"] = object["contentType"].clone();
        asset["checksum"] = object["checksum"].clone();
        asset["objectVersion"] = object["versionId"].clone();
        asset["status"] = json!("pending");
        asset["storage"] = object.clone();

        let mut evidence = record(row, &format!("upload-evidence-{upload_id}"), at);
        evidence["subjectType"] = json!("asset");
        evidence["subjectId"] = json!(id);
        evidence["source"] = json!("reference.upload");
        evidence["payload"] = completion;

        let mut audit = record(row, &format!("upload-audit-{upload_id}"), at);
        audit["action"] = json!("asset.upload_completed");
        audit["actorId"] = v["actorId"].clone();
        audit["subjectId"] = json!(id);
        audit["payload"] = json!({"workId":v["workId"],"uploadId":upload_id});
        Ok(Recovery::Completed {
            upload,
            usage,
            asset,
            evidence,
            audit,
        })
    }
}
