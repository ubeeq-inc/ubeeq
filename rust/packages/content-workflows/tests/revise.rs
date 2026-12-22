use serde_json::{Value, json};
use ubeeq_content_workflows::{
    Scope,
    commands::{Error, Plan, revise::Revise},
};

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

fn body(patch: Value) -> Value {
    json!({"operationId":"revise","expectedRevision":7,"patch":patch})
}
fn plan(row: &Value, patch: Value) -> Result<Plan, Error> {
    Revise::parse("w", &body(patch))?.plan(scope(), Some(row), None, true, NOW)
}
fn photo(id: &str) -> Value {
    json!({"id":id,"operationId":format!("add-{id}"),"filename":"Private.png","media":"image",
        "role":"original","state":"ready","sourceFileId":format!("source-{id}"),"targets":[],
        "provenance":"uploaded_original"})
}

#[test]
fn revised_draft_is_a_single_edit_with_the_existing_receipt_shape() {
    let row = draft();
    let input =
        body(json!({"title":"Daylight","checkpoint":"organize","arrangementConfirmed":true}));
    let cmd = Revise::parse("w", &input).unwrap();
    assert_eq!(cmd.operation_id(), "revise");
    assert_eq!(cmd.workflow_id(), "w");
    let plan = cmd.plan(scope(), Some(&row), None, false, NOW).unwrap();
    let update = plan.update.unwrap();
    assert_eq!(update.draft["revision"], 8);
    assert_eq!(update.draft["title"], "Daylight");
    assert_eq!(update.draft["checkpoint"], "organize");
    assert_eq!(update.draft["operationIds"], json!(["first", "revise"]));
    assert!(update.draft.get("review").is_none());
    assert_eq!(update.receipt["result"], update.draft);
    assert_eq!(row["title"], "Private draft");
    let replay = cmd
        .plan(scope(), None, Some(&update.receipt), false, NOW)
        .unwrap();
    assert_eq!(replay.response, plan.response);
    assert!(replay.update.is_none());
    let changed = body(json!({"title":"Dusk"}));
    assert_eq!(
        Revise::parse("w", &changed)
            .unwrap()
            .plan(scope(), None, Some(&update.receipt), true, NOW)
            .unwrap_err()
            .status,
        409
    );
    for (key, value) in [
        ("creatorId", json!("foreign")),
        ("tenantId", json!("foreign")),
        ("state", json!("completed")),
        ("revision", json!(9)),
    ] {
        let mut bad = update.receipt.clone();
        bad["result"][key] = value;
        assert_eq!(
            cmd.plan(scope(), None, Some(&bad), true, NOW)
                .unwrap_err()
                .status,
            503
        );
    }
}

#[test]
fn collection_selection_requires_current_management_including_replay() {
    let row = draft();
    let input = body(json!({"arrangement":"collection","arrangementConfirmed":true}));
    let cmd = Revise::parse("w", &input).unwrap();
    let update = cmd
        .plan(scope(), Some(&row), None, true, NOW)
        .unwrap()
        .update
        .unwrap();
    for prior in [None, Some(&update.receipt)] {
        assert_eq!(
            cmd.plan(scope(), Some(&row), prior, false, NOW)
                .unwrap_err()
                .status,
            403
        );
    }
    let mut stored = row.clone();
    stored["units"] = json!([{"kind":"work","id":"art","revision":3}]);
    stored["arrangement"] = json!("work");
    assert_eq!(
        cmd.plan(scope(), Some(&stored), None, true, NOW)
            .unwrap_err()
            .status,
        409
    );
    let mut other = row.clone();
    other["creatorId"] = json!("elsewhere");
    assert_eq!(
        cmd.plan(scope(), Some(&other), None, true, NOW)
            .unwrap_err()
            .status,
        404
    );
}

#[test]
fn classification_and_order_can_only_refer_to_the_retained_objects() {
    let mut row = draft();
    row["objects"] = json!([photo("a"), photo("b")]);
    let patch = json!({"classifications":[{"id":"b","role":"preview","targets":["a"]}],"objectOrder":["b","a"]});
    let saved = plan(&row, patch.clone()).unwrap().update.unwrap().draft;
    let preview = &saved["objects"][0];
    assert_eq!(preview["sourceFileId"], "source-b");
    assert_eq!(preview["provenance"], "uploaded_prepared");
    assert_eq!(preview["targets"], json!(["a"]));
    assert_eq!(saved["arrangement"], "work");
    for bad in [
        json!({"objectOrder":["a","a"]}),
        json!({"objectOrder":["a","foreign"]}),
        json!({"classifications":[{"id":"b","role":"preview","targets":["other"]}]}),
        json!({"classifications":[{"id":"b","role":"preview","targets":["a"]},{"id":"a","role":"excluded","targets":[]}]}),
        json!({"classifications":[{"id":"b","role":"preview","targets":vec!["a";251]}]}),
    ] {
        assert_eq!(plan(&row, bad).unwrap_err().status, 400);
    }
    row["objects"][1]["result"] = json!({"kind":"work","id":"art","revision":1});
    assert_eq!(plan(&row, patch).unwrap_err().status, 409);
}

#[test]
fn child_collections_keep_the_observed_identity_and_revision() {
    let mut row = draft();
    let previous = json!({"id":"one","kind":"collection","revision":7});
    let extra = json!({"id":"two","kind":"collection","revision":9});
    row["hierarchy"] = json!({"children":[previous],"state":"applied"});
    let mut child = photo("reference");
    child["existingCollection"] = extra.clone();
    child["provenance"] = json!("existing");
    row["objects"] = json!([child]);
    let same = plan(&row, json!({"childCollectionIds":["one"]}))
        .unwrap()
        .response;
    assert_eq!(same["hierarchy"]["state"], "applied");
    let changed = plan(&row, json!({"childCollectionIds":["two","one"]}))
        .unwrap()
        .response;
    assert_eq!(changed["hierarchy"]["children"], json!([extra, previous]));
    assert_eq!(changed["hierarchy"]["state"], "draft");
    for ids in [
        json!(["two", "two"]),
        json!(["missing"]),
        json!([extra]),
        json!(["reference"]),
    ] {
        assert_eq!(
            plan(&row, json!({"childCollectionIds":ids}))
                .unwrap_err()
                .status,
            400
        );
    }
}

#[test]
fn pending_order_removes_orphaned_metadata_and_selects_a_retained_primary() {
    let mut row = draft();
    row["changes"] = json!({"id":"plan","state":"applied","target":{"kind":"work","id":"album","revision":3},
        "orderedIds":["a","b"],"additions":["c"],"replacements":[],"primaryId":"a",
        "componentMetadata":{"a":{"caption":"archived"},"b":{"altText":"still here"}}});
    let saved = plan(&row, json!({"pendingOrder":["b","c"]}))
        .unwrap()
        .response;
    assert_eq!(saved["changes"]["state"], "draft");
    assert_eq!(saved["changes"]["primaryId"], "b");
    assert_eq!(
        saved["changes"]["componentMetadata"],
        json!({"b":{"altText":"still here"}})
    );
    let empty = plan(&row, json!({"pendingOrder":[]})).unwrap().response;
    assert!(empty["changes"].get("primaryId").is_none());
    for patch in [
        json!({"primaryId":"c"}),
        json!({"pendingOrder":["c","foreign"]}),
        json!({"componentMetadata":{"a":{"secret":"extra"}}}),
        json!({"pendingOrder":["a"],"componentMetadata":{"b":{"caption":"excluded"}}}),
        json!({"componentMetadata":{"b":{"caption":"🎨".repeat(1001)}}}),
    ] {
        assert_eq!(plan(&row, patch).unwrap_err().status, 400);
    }
    let unchanged = plan(&row, json!({"primaryId":"a","pendingOrder":["a","b"]}))
        .unwrap()
        .response;
    assert_eq!(unchanged["changes"]["state"], "applied");
}

#[test]
fn refuse_unsupported_fields_and_stale_or_oversized_writes() {
    let mut row = draft();
    for patch in [
        Value::Null,
        json!([]),
        json!({"revision":20}),
        json!({"state":"accepted"}),
        json!({"objects":[]}),
        json!({"title":"🎵".repeat(151)}),
        json!({"checkpoint":"release"}),
        json!({"settings":{}}),
    ] {
        assert_eq!(plan(&row, patch).unwrap_err().status, 400);
    }
    row["revision"] = json!(8);
    assert_eq!(plan(&row, json!({})).unwrap_err().status, 409);
    row["revision"] = json!(7);
    row["objects"] = json!([photo("a"), photo("b")]);
    for i in 0..2 {
        row["objects"][i]["text"] = json!("a".repeat(95_000))
    }
    assert_eq!(
        plan(&row, json!({})).unwrap_err().message,
        "This preparation is too large. Split it into smaller batches."
    );
}
