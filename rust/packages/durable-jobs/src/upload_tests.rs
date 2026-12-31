use super::upload::{Pending, Scope, record_id};
use serde_json::{Value, json};

const AT: &str = "2025-01-02T03:04:05.006Z";
const ID: &str = "job-6415db2a66c489c73a66b98b185d6346";
const KEY: &str = "5bfa45e3508fd51dd51fa2aee7badb3a1e434227c70aec81bb9e8d88d235c075";
const SCOPE: Scope<'_> = Scope {
    instance: "site",
    cell: "cell",
    region: "here",
};

pub(crate) fn fixture() -> (Value, Value) {
    // Known answers from the original sorted-JSON and cell-scoped queue formats.
    let mut row = json!({"instanceId":"site","homeCellId":"cell","dataHomeRegion":"here","dataHomeAssignedAt":AT,"routingRevision":1,"revision":4,"createdAt":AT,"updatedAt":AT});
    let mut asset = row.clone();
    let object = json!({"key":"cells/cell/creators/owner/uploads/upload-7","bucket":"cell","scope":"private","contentType":"image/png","byteLength":12});
    let mut stored = object.clone();
    let checksum = "c".repeat(64);
    stored["checksum"] = json!(checksum);
    stored["versionId"] = json!("v3");
    stored["writtenAt"] = json!(AT);
    row["id"] = json!("upload-f5680755c81d7d83254540ec1e78629e96ca3ca443419304b876e5fe1e1a2aa0");
    row["namespace"] = json!("runtime-upload");
    row["scopeId"] = json!("owner");
    row["key"] = json!("upload-7");
    row["value"] = json!({"uploadId":"upload-7","actorId":"member","schemaVersion":1,
       "assetId":format!("asset-{KEY}"),"workId":"work","creatorId":"owner",
       "expected":{"mimeType":"image/png","byteLength":12},
       "requestHash":"54b5245e6bf0a88db0a38e33a11742b22f78fb9251050e71c905ab89ffc24810",
       "phase":"completed","queueState":"pending","expiresAt":AT,"completedAt":AT,
       "object":object,"provider":{"uploadId":"remote","object":object,"expiresAt":AT},
       "completion":{"checksum":checksum,"byteLength":12},"completedObject":stored,
       "correlationId":"trace","other":{"retain":true}});
    asset["id"] = row["value"]["assetId"].clone();
    asset["uploadId"] = json!("upload-7");
    asset["storage"] = stored;
    asset["objectVersion"] = json!("v3");
    asset["checksum"] = json!(checksum);
    asset["creatorId"] = json!("owner");
    asset["workId"] = json!("work");
    asset["mimeType"] = json!("image/png");
    asset["status"] = json!("pending");
    (row, asset)
}

#[test]
fn plans_original_queue_and_preserves_unknown_fields() {
    let (row, asset) = fixture();
    assert_eq!(record_id("site", "upload-7"), row["id"]);
    let pending = Pending::inspect(SCOPE, &row, &asset).unwrap();
    assert_eq!(pending.job_id(), ID);
    let result = pending.plan(None, AT).unwrap();
    assert_eq!(
        result.notification(),
        Some(json!({"id":ID,"type":"asset.process","cellId":"cell"}))
    );
    assert_eq!(
        result.create.unwrap(),
        json!({"id":ID,"cellId":"cell","type":"asset.process",
        "payload":{"assetId":asset["id"]},"idempotencyKey":format!("asset-process:asset-{KEY}:v3"),
        "correlationId":"trace","requestCorrelationId":"trace","state":"queued","attempt":0,
        "maxAttempts":3,"createdAt":AT,"updatedAt":AT,"availableAt":AT,"revision":1})
    );
    let mut expected = row.clone();
    expected["revision"] = json!(5);
    expected["value"]["jobId"] = json!(ID);
    expected["value"]["queueState"] = json!("queued");
    assert_eq!(result.upload, expected);
    assert!(Pending::inspect(SCOPE, &result.upload, &asset).is_err());
}

#[test]
fn admits_accounted_versions_and_checks_the_original_storage_key() {
    let (mut row, asset) = fixture();
    row["value"]["accounting"] = json!({"state":"reserved","key":format!("upload-original:{KEY}")});
    row["value"]
        .as_object_mut()
        .unwrap()
        .remove("correlationId");
    let job = Pending::inspect(SCOPE, &row, &asset)
        .unwrap()
        .plan(None, AT)
        .unwrap()
        .create
        .unwrap();
    assert!(job["requestCorrelationId"].is_null());
    assert!(job.get("correlationId").is_none());
    for (k, v) in [("state", "pending"), ("key", "upload-original:other")] {
        let mut invalid = row.clone();
        invalid["value"]["accounting"][k] = json!(v);
        assert!(Pending::inspect(SCOPE, &invalid, &asset).is_err());
    }
    row["value"]["completedObject"]["writtenAt"] = json!("yesterday");
    let mut asset = asset;
    asset["storage"] = row["value"]["completedObject"].clone();
    assert!(Pending::inspect(SCOPE, &row, &asset).is_err());
}

#[test]
fn preserves_existing_jobs_including_leases_and_terminal_outcomes() {
    let (row, mut asset) = fixture();
    let mut job = Pending::inspect(SCOPE, &row, &asset)
        .unwrap()
        .plan(None, AT)
        .unwrap()
        .create
        .unwrap();
    asset["status"] = json!("ready");
    let pending = Pending::inspect(SCOPE, &row, &asset).unwrap();
    assert!(pending.plan(None, AT).is_err());
    for state in [
        "queued",
        "leased",
        "retry_scheduled",
        "completed",
        "dead_lettered",
        "cancelled",
    ] {
        job["state"] = json!(state);
        job["correlationId"] = json!("later-lease");
        let receipt = pending.plan(Some(&job), AT).unwrap();
        assert_eq!(receipt.upload["value"]["jobId"], ID);
        assert!(receipt.create.is_none() && receipt.notification().is_none());
    }
    for key in [
        "id",
        "cellId",
        "type",
        "payload",
        "idempotencyKey",
        "instanceId",
        "creatorId",
        "dataHomeRegion",
        "state",
    ] {
        let mut changed = job.clone();
        changed[key] = json!("conflict");
        assert!(pending.plan(Some(&changed), AT).is_err(), "{key}");
    }
}

#[test]
fn stale_or_misrouted_claims_cannot_schedule_processing() {
    let (row, asset) = fixture();
    for path in [
        "/id",
        "/instanceId",
        "/namespace",
        "/key",
        "/homeCellId",
        "/dataHomeRegion",
        "/routingRevision",
        "/scopeId",
        "/value/creatorId",
        "/value/uploadId",
        "/value/workId",
        "/value/assetId",
        "/value/phase",
        "/value/queueState",
        "/value/schemaVersion",
        "/value/expected/byteLength",
        "/value/requestHash",
        "/value/expiresAt",
        "/value/provider/object/key",
        "/value/completion/checksum",
        "/value/completedObject/versionId",
    ] {
        let mut invalid = row.clone();
        *invalid.pointer_mut(path).unwrap() = json!("wrong");
        assert!(Pending::inspect(SCOPE, &invalid, &asset).is_err(), "{path}");
    }
    for field in [
        "id",
        "instanceId",
        "creatorId",
        "workId",
        "uploadId",
        "homeCellId",
        "dataHomeRegion",
        "routingRevision",
        "objectVersion",
        "checksum",
        "storage",
        "mimeType",
    ] {
        let mut invalid = asset.clone();
        invalid[field] = json!("wrong");
        assert!(Pending::inspect(SCOPE, &row, &invalid).is_err(), "{field}");
    }
    let mut changed = row.clone();
    let mut asset = asset;
    {
        let object = &mut changed["value"];
        for pointer in [
            "/object/key",
            "/provider/object/key",
            "/completedObject/key",
        ] {
            *object.pointer_mut(pointer).unwrap() =
                json!("cells/cell/creators/other/uploads/upload-7");
        }
    }
    asset["storage"] = changed["value"]["completedObject"].clone();
    assert!(Pending::inspect(SCOPE, &changed, &asset).is_err());
}

#[test]
fn rejects_invalid_acceptance_time_and_revision_overflow() {
    let (mut row, asset) = fixture();
    assert!(
        Pending::inspect(SCOPE, &row, &asset)
            .unwrap()
            .plan(None, "tomorrow")
            .is_err()
    );
    row["revision"] = json!(super::MAX);
    assert!(
        Pending::inspect(SCOPE, &row, &asset)
            .unwrap()
            .plan(None, AT)
            .is_err()
    );
}
