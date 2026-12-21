use serde_json::{Value, json};
use ubeeq_content_workflows::Scope;
use ubeeq_content_workflows::commands::objects::stage::*;

const NOW: &str = "2026-02-21T02:03:04.000Z";

fn draft() -> Value {
    json!({"id":"w","tenantId":"tenant","creatorId":"c","actorId":"prior",
        "schemaVersion":1,"revision":7,"state":"draft","title":"Private draft",
        "updatedAt":NOW,"createdAt":NOW,"entry":{"intent":"new"},
        "checkpoint":"content","units":[],"objects":[],"operationIds":["first"],
        "previews":[],"review":{"id":"expired"},
        "settings":{"access":"private","discovery":false,"preview":"none",
            "previewWatermark":true,"previewMaxWidth":1600,"publishDestinations":[],
            "announce":{"mode":"draft","destinationIds":[],"delayMs":0}}})
}
fn scope() -> Scope<'static> {
    Scope::new("tenant", "c").unwrap()
}

fn request() -> Value {
    json!({"expectedRevision":7,"operationId":"op","upload":{
        "originalFilename":"  sky.1.png  ","mimeType":" image/png ","sizeBytes":65536,
        "checksumSha256":"b".repeat(64),"creatorId":"foreign","fileId":"untrusted",
        "downloadable":true,"storageKey":"../unsafe","uploadState":"ready","url":"secret"
    }})
}
fn intake(row: &Value) -> Intake<'_> {
    Intake {
        draft: Some(row),
        receipt: None,
        current_file: None,
        publishing_work: None,
        now: NOW,
        prefix: "c/originals/",
        max_bytes: 65536,
    }
}

#[test]
fn stages_only_normalized_private_metadata_and_invalidates_review() {
    let body = request();
    let cmd = Stage::parse("w", &body).unwrap();
    assert_eq!(cmd.operation_id(), "op");
    assert_eq!(cmd.workflow_id(), "w");
    assert_eq!(cmd.file_id(), "c1e0601a60b987d46cdc72b436d732830fba58ea");
    assert_eq!(cmd.object_id(), "8bada4e1249910c7763e7cc5e7767706e31b668e");
    let mut row = draft();
    row["title"] = json!("");
    let plan = cmd.plan(scope(), intake(&row)).unwrap();
    let update = plan.update.unwrap();
    let file = &plan.response["file"];
    assert_eq!(file["creatorId"], "c");
    assert_eq!(
        file["storageKey"],
        format!("c/originals/{}/source", cmd.file_id())
    );
    assert_eq!(file["checksumSha256"], "b".repeat(64));
    assert_eq!(file["uploadState"], "pending");
    assert_eq!(file["downloadable"], false);
    assert_eq!(file["originalFilename"], "sky.1.png");
    assert_eq!(file["sourceKind"], "image");
    assert_eq!(file["mimeType"], "image/png");
    assert_eq!(file["revision"], 1);
    assert_eq!(update.draft["title"], "sky.1");
    assert_eq!(update.draft["revision"], 8);
    assert_eq!(update.draft["objects"][0]["state"], "pending");
    assert_eq!(update.draft["objects"][0]["sourceFileId"], cmd.file_id());
    assert_eq!(update.draft["objects"][0]["id"], cmd.object_id());
    assert!(update.draft.get("review").is_none());
    assert_eq!(update.receipt["result"]["file"], *file);
    assert_eq!(update.receipt["result"]["draft"], update.draft);
    assert!(!update.receipt.to_string().contains("secret"));
    assert!(!plan.response.to_string().contains("untrusted"));
    assert_eq!(row["revision"], 7);
}

#[test]
fn prepared_preview_retains_the_selected_target_and_title() {
    let mut row = draft();
    row["entry"] = json!({"intent":"preview","target":{"kind":"work","id":"art","revision":7}});
    let body = request();
    let plan = Stage::parse("w", &body)
        .unwrap()
        .plan(scope(), intake(&row))
        .unwrap();
    let item = &plan.response["draft"]["objects"][0];
    assert_eq!(item["role"], "preview");
    assert_eq!(item["provenance"], "uploaded_prepared");
    assert_eq!(item["targets"], json!(["art"]));
    assert_eq!(plan.response["draft"]["title"], "Private draft");
}

#[test]
fn replay_requires_the_pending_original_and_a_matching_intent() {
    let row = draft();
    let body = request();
    let cmd = Stage::parse("w", &body).unwrap();
    let plan = cmd.plan(scope(), intake(&row)).unwrap();
    let receipt = plan.update.unwrap().receipt;
    let file = &plan.response["file"];
    let replay = |file: Option<&Value>| {
        cmd.plan(
            scope(),
            Intake {
                receipt: Some(&receipt),
                current_file: file,
                now: "2026-03-03T00:00:00.000Z",
                ..intake(&row)
            },
        )
    };
    let same = replay(Some(file)).unwrap();
    assert!(same.update.is_none());
    assert_eq!(same.response, plan.response);
    assert_eq!(replay(None).unwrap_err().status, 409);
    for (field, value) in [
        ("restricted", json!(true)),
        ("uploadState", json!("ready")),
        ("creatorId", json!("other")),
        ("storageKey", json!("a/b")),
        ("revision", json!(2)),
    ] {
        let mut changed = file.clone();
        changed[field] = value;
        assert_eq!(replay(Some(&changed)).unwrap_err().status, 409);
    }
    let mut changed = body.clone();
    changed["upload"]["sizeBytes"] = json!(3);
    assert_eq!(
        Stage::parse("w", &changed)
            .unwrap()
            .plan(
                scope(),
                Intake {
                    receipt: Some(&receipt),
                    current_file: Some(file),
                    ..intake(&row)
                }
            )
            .unwrap_err()
            .status,
        409
    );
    assert_eq!(
        cmd.plan(
            scope(),
            Intake {
                current_file: Some(file),
                ..intake(&row)
            }
        )
        .unwrap_err()
        .status,
        409
    );
}

#[test]
fn reject_corrupt_or_misbound_replay_records() {
    let body = request();
    let row = draft();
    let cmd = Stage::parse("w", &body).unwrap();
    let plan = cmd.plan(scope(), intake(&row)).unwrap();
    let receipt = plan.update.unwrap().receipt;
    let replay = |receipt: &Value, prefix: &str| {
        cmd.plan(
            scope(),
            Intake {
                prefix,
                receipt: Some(receipt),
                current_file: Some(&plan.response["file"]),
                ..intake(&row)
            },
        )
        .unwrap_err()
    };
    for target in [
        "/result/objectId",
        "/result/draft/objects/0/sourceFileId",
        "/result/draft/tenantId",
        "/result/draft/operationIds/1",
        "/result/file/storageKey",
        "/result/file/createdAt",
    ] {
        let mut changed = receipt.clone();
        *changed.pointer_mut(target).unwrap() = json!("other");
        assert_eq!(replay(&changed, "c/originals/").status, 503);
    }
    assert_eq!(replay(&receipt, "different/").status, 503);
}

#[test]
fn enforce_current_work_ownership_before_initial_save_and_replay() {
    let mut body = request();
    body["upload"]["publishingWorkId"] = json!("asset");
    let row = draft();
    let cmd = Stage::parse("w", &body).unwrap();
    let work = json!({"tenantId":"tenant","creatorId":"c","workId":"asset"});
    assert_eq!(
        cmd.upload(scope(), Some(&row), None, 65536)
            .unwrap()
            .work_id(),
        Some("asset")
    );
    let plan = cmd
        .plan(
            scope(),
            Intake {
                publishing_work: Some(&work),
                ..intake(&row)
            },
        )
        .unwrap();
    let receipt = plan.update.unwrap().receipt;
    let file = &plan.response["file"];
    assert_eq!(file["metadata"]["publishingWorkId"], "asset");
    for (field, value) in [
        ("tenantId", "foreign"),
        ("creatorId", "other"),
        ("workId", "another"),
        ("status", "archived"),
        ("deletedAt", NOW),
        ("archivedAt", NOW),
    ] {
        let mut changed = work.clone();
        changed[field] = json!(value);
        for seen in [None, Some(&receipt)] {
            let err = cmd
                .plan(
                    scope(),
                    Intake {
                        receipt: seen,
                        publishing_work: Some(&changed),
                        current_file: seen.map(|_| file),
                        ..intake(&row)
                    },
                )
                .unwrap_err();
            assert_eq!(err.status, 400);
        }
    }
    assert_eq!(cmd.plan(scope(), intake(&row)).unwrap_err().status, 400);
}

#[test]
fn check_input_limits_and_private_storage_namespace() {
    let body = request();
    for (key, invalid) in [
        ("sizeBytes", json!(0)),
        ("sizeBytes", json!(65537)),
        ("sizeBytes", json!(1.2)),
        ("sizeBytes", json!("1")),
        ("mimeType", json!("a/b/c")),
        ("mimeType", json!("a/")),
        ("originalFilename", json!("🖼".repeat(128))),
        ("originalFilename", json!("a\0b")),
        ("checksumSha256", json!("F".repeat(64))),
        ("checksumSha256", Value::Null),
    ] {
        let mut input = body["upload"].clone();
        input[key] = invalid;
        let Err(err) = Upload::parse(&input, 65536) else {
            panic!("accepted {key}")
        };
        assert_eq!(err.status, 400);
    }
    let spec = Upload::parse(&body["upload"], 65536).unwrap();
    for prefix in [
        "",
        "/",
        "other/../",
        "c//",
        "/c/",
        "c\\key/",
        "c",
        "c?query/",
    ] {
        assert_eq!(
            spec.prepare(scope(), None, "f", prefix, NOW)
                .unwrap_err()
                .status,
            503
        );
    }
    for file in ["", ".", "..", "../../other", "evil%2Fname", "x#y", "\\"] {
        assert_eq!(
            spec.prepare(scope(), None, file, "c/", NOW)
                .unwrap_err()
                .status,
            400
        );
    }
}

#[test]
fn enforce_revision_scope_and_object_limits() {
    let body = request();
    let cmd = Stage::parse("w", &body).unwrap();
    let mut row = draft();
    for (field, value, status) in [
        ("tenantId", json!("other"), 404),
        ("creatorId", json!("other"), 404),
        ("id", json!("wrong"), 404),
        ("state", json!("completed"), 409),
        ("revision", json!(8), 409),
    ] {
        let mut changed = row.clone();
        changed[field] = value;
        assert_eq!(
            cmd.plan(scope(), intake(&changed)).unwrap_err().status,
            status
        );
    }
    row["objects"]=Value::Array((0..250).map(|i|json!({"id":format!("object-{i}"),"media":"image","state":"ready",
        "role":"original","operationId":"before","targets":[],"provenance":"uploaded_original","filename":"image.jpg"})).collect());
    assert_eq!(
        cmd.plan(scope(), intake(&row)).unwrap_err().message,
        "Choose up to 250 intake objects."
    );
}
