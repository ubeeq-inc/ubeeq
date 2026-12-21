use serde_json::{Value, json};
use ubeeq_content_workflows::Scope;
use ubeeq_content_workflows::commands::objects::*;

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

fn request(input: Value) -> Value {
    json!({"operationId":"add_1","expectedRevision":7,"object":input})
}
fn writing(body: Value) -> Value {
    request(json!({"media":"article","text":"hello","body":body}))
}
fn source() -> Value {
    json!({"creatorId":"c","fileId":"f","tenantId":"tenant","sizeBytes":5,"uploadState":"ready",
        "sourceKind":"image","storageKey":"private","checksumSha256":"a".repeat(64)})
}
fn verified<'a>(file: &'a Value, current: Option<&'a Value>, sha256: &'a str) -> Evidence<'a> {
    Evidence {
        original: Some(InspectedOriginal {
            inspected: file,
            current,
            sha256,
        }),
        ..Default::default()
    }
}

#[test]
fn writes_only_checked_original_metadata_and_guards_the_replay() {
    let input = request(json!({"sourceFileId":"f","checksum":"untrusted","storageKey":"wrong"}));
    let cmd = ObjectCommand::append("w", &input).unwrap();
    assert_eq!(cmd.operation_id(), "add_1");
    assert_eq!(cmd.workflow_id(), "w");
    let file = source();
    let sha = "a".repeat(64);
    assert_eq!(
        cmd.dependencies(scope(), Some(&draft()), false, None)
            .unwrap(),
        Required::Original("f".into())
    );
    let evidence = || verified(&file, Some(&file), &sha);
    let plan = cmd
        .plan(scope(), Some(&draft()), None, evidence(), NOW)
        .unwrap();
    let item = &plan.response["objects"][0];
    assert_eq!(item["checksum"], sha);
    assert_eq!(item["id"].as_str().unwrap().len(), 40);
    assert_eq!(item["media"], "image");
    assert!(item.get("storageKey").is_none());
    assert!(plan.response.get("review").is_none());
    let mut receipt = plan.update.unwrap().receipt;
    assert!(
        cmd.plan(scope(), None, Some(&receipt), evidence(), NOW)
            .unwrap()
            .update
            .is_none()
    );
    receipt["result"]["objects"][0]["sourceFileId"] = json!("other");
    assert_eq!(
        cmd.plan(scope(), None, Some(&receipt), evidence(), NOW)
            .unwrap_err()
            .status,
        503
    );
}

#[test]
fn do_not_attach_a_changed_unowned_or_unverified_file() {
    let input = request(json!({"sourceFileId":"f"}));
    let cmd = ObjectCommand::append("w", &input).unwrap();
    let file = source();
    let sha = "a".repeat(64);
    let plan = |e: Evidence<'_>| cmd.plan(scope(), Some(&draft()), None, e, NOW).unwrap_err();
    for (key, value) in [
        ("tenantId", json!("else")),
        ("fileId", json!("other")),
        ("creatorId", json!("other")),
        ("restricted", json!(true)),
        ("uploadState", json!("pending")),
    ] {
        let mut other = file.clone();
        other[key] = value;
        assert_eq!(
            plan(verified(&other, Some(&other), &sha)).code,
            "missing_original"
        );
        assert_eq!(
            plan(verified(&file, Some(&other), &sha)).code,
            "revision_conflict"
        );
    }
    assert_eq!(plan(verified(&file, None, &sha)).status, 409);
    for bad in ["b".repeat(64), "x".repeat(64), "a".repeat(63)] {
        assert_eq!(plan(verified(&file, Some(&file), &bad)).status, 503);
    }
}

#[test]
fn completion_preserves_the_staged_preview_and_ignores_client_source_and_hash() {
    let mut row = draft();
    row["objects"] = json!([{"id":"ticket","operationId":"staged","sourceFileId":"f","filename":"sample.png",
      "media":"image","role":"preview","targets":["work"],"state":"pending","provenance":"uploaded_prepared"}]);
    let body = json!({"operationId":"finish","expectedRevision":7,"sourceFileId":"other","checksum":"wrong"});
    let cmd = ObjectCommand::complete("w", "ticket", &body).unwrap();
    let file = source();
    assert_eq!(
        cmd.dependencies(scope(), Some(&row), false, None).unwrap(),
        Required::Original("f".into())
    );
    assert_eq!(
        cmd.plan(scope(), Some(&row), None, Evidence::default(), NOW)
            .unwrap_err()
            .code,
        "processing_pending"
    );
    let sha = "a".repeat(64);
    let saved = cmd
        .plan(
            scope(),
            Some(&row),
            None,
            verified(&file, Some(&file), &sha),
            NOW,
        )
        .unwrap()
        .update
        .unwrap();
    row["objects"][0]["state"] = json!("ready");
    row["objects"][0]["checksum"] = json!(sha);
    assert_eq!(row["objects"], saved.draft["objects"]);
    row["objects"]
        .as_array_mut()
        .unwrap()
        .push(saved.draft["objects"][0].clone());
    assert_eq!(
        cmd.dependencies(scope(), Some(&row), false, None)
            .unwrap_err()
            .status,
        503
    );
}

#[test]
fn normalize_nested_editor_input_and_require_explicit_asset_reads() {
    let input = writing(
        json!([{"type":"section","children":[{"type":"image","mediaId":" a ","assetId":"unused"},
        {"type":"file","fileId":"not-an-asset"},{"type":"audio","assetId":"a"}]}, {"type":"unknown","assetId":"unknown"}]),
    );
    let cmd = ObjectCommand::append("w", &input).unwrap();
    assert_eq!(
        cmd.dependencies(scope(), Some(&draft()), false, None)
            .unwrap(),
        Required::Assets(["a".into()].into())
    );
    assert_eq!(
        cmd.plan(scope(), Some(&draft()), None, Evidence::default(), NOW)
            .unwrap_err()
            .status,
        503
    );
    let asset = json!({"tenantId":"tenant","assetId":"a","creatorId":"c"});
    let result = |asset: Option<&Value>| {
        cmd.plan(
            scope(),
            Some(&draft()),
            None,
            Evidence {
                assets: [("a".to_owned(), asset)].into(),
                ..Default::default()
            },
            NOW,
        )
    };
    assert_eq!(result(None).unwrap_err().code, "content_held");
    for field in ["tenantId", "creatorId", "assetId", "deletedAt"] {
        let mut other = asset.clone();
        other[field] = json!("else");
        assert_eq!(result(Some(&other)).unwrap_err().code, "content_held");
    }
    let response = result(Some(&asset)).unwrap().response;
    let blocks = &response["objects"][0]["body"][0]["blocks"];
    assert_eq!(blocks[0]["blockId"], "section-1/image-1");
    assert_eq!(blocks[0]["mediaId"], "a");
    assert_eq!(blocks[1]["fileId"], "not-an-asset");
}

#[test]
fn bound_unsupported_blocks_and_never_store_secret_metadata() {
    let mut deep = Value::Null;
    for _ in 0..64 {
        deep = json!([deep])
    }
    for body in [
        json!([{"type":"unknown","data":deep}]),
        json!([{"type":"unknown","data":vec![0;10000]}]),
    ] {
        assert_eq!(
            ObjectCommand::append("w", &writing(body))
                .unwrap_err()
                .status,
            400
        )
    }
    for body in [
        json!([{"type":"image","payload":{"client_secret":"hidden"}}]),
        json!([{"type":"file","data":{"storageKey":"hidden"}}]),
    ] {
        let input = writing(body);
        let err = ObjectCommand::append("w", &input)
            .unwrap()
            .plan(scope(), Some(&draft()), None, Evidence::default(), NOW)
            .unwrap_err();
        assert_eq!(err.status, 503);
        assert!(!err.message.contains("hidden"));
    }
}

#[test]
fn keep_child_hierarchy_and_reauthorize_manager_on_replay() {
    let reference = json!({"id":"k","kind":"collection","revision":3});
    let input = request(json!({"collection":reference}));
    let cmd = ObjectCommand::append("w", &input).unwrap();
    let profile = json!({"collectionId":"k","creatorId":"c","tenantId":"tenant","title":"Volume","revision":3});
    let store = |row: &Value| {
        cmd.plan(
            scope(),
            Some(row),
            None,
            Evidence {
                can_manage: true,
                profile: Some(&profile),
                ..Default::default()
            },
            NOW,
        )
    };
    let mut row = draft();
    let saved = store(&row).unwrap().update.unwrap();
    assert_eq!(saved.draft["hierarchy"]["children"], json!([reference]));
    assert_eq!(
        saved.draft["settings"]["structure"]["collectionType"],
        "volume"
    );
    assert_eq!(
        cmd.plan(
            scope(),
            None,
            Some(&saved.receipt),
            Evidence::default(),
            NOW
        )
        .unwrap_err()
        .status,
        403
    );
    row["hierarchy"] = saved.draft["hierarchy"].clone();
    assert_eq!(store(&row).unwrap_err().status, 400);
    row["creatorId"] = json!("other");
    assert_eq!(store(&row).unwrap_err().status, 404);
}

#[test]
fn reject_the_251st_item_and_bound_generated_child_identities() {
    let mut row = draft();
    row["objects"]=Value::Array((0..250).map(|i|json!({"id":format!("object-{i}"),"media":"image","state":"ready",
        "role":"original","operationId":"before","targets":[],"provenance":"uploaded_original","filename":"image.jpg"})).collect());
    let input = writing(json!([]));
    let err = ObjectCommand::append("w", &input)
        .unwrap()
        .plan(scope(), Some(&row), None, Evidence::default(), NOW)
        .unwrap_err();
    assert_eq!(err.message, "Choose up to 250 intake objects.");
    let input = writing(
        json!([{"type":"section","id":"z".repeat(1000),"children":vec![json!({"type":"paragraph"});200]}]),
    );
    let err = ObjectCommand::append("w", &input)
        .unwrap()
        .plan(scope(), Some(&draft()), None, Evidence::default(), NOW)
        .unwrap_err();
    assert_eq!(err.status, 400);
    assert!(err.message.contains("too large"));
}
