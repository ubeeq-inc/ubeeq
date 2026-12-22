use serde_json::{Value, json};
use ubeeq_content_workflows::{
    Scope,
    commands::{
        Error, References, Snapshot, State, Unit,
        save::{Decision, Save, SavePlan},
    },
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

fn photo(id: &str) -> Value {
    json!({"id":id,"operationId":format!("add-{id}"),"filename":"Private.png","media":"image",
        "role":"original","state":"ready","sourceFileId":format!("source-{id}"),"targets":[],
        "provenance":"uploaded_original"})
}

fn ready() -> Value {
    let mut row = draft();
    row["objects"] = json!([photo("original")]);
    row["arrangement"] = json!("work");
    row["arrangementConfirmed"] = json!(true);
    row
}
fn body() -> Value {
    json!({"operationId":"save","expectedRevision":7})
}
fn plan(
    row: Option<&Value>,
    receipt: Option<&Value>,
    refs: &References,
) -> Result<SavePlan, Error> {
    Save::parse("w", &body())?.plan(
        scope(),
        State {
            draft: row,
            receipt,
            ..Default::default()
        },
        refs,
        &draft()["settings"],
        NOW,
    )
}
#[test]
fn incomplete_draft_has_no_operation_and_replays_the_projection() {
    let mut row = draft();
    row["internal"] = json!("private");
    let initial = plan(Some(&row), None, &References::default()).unwrap();
    let Decision::Incomplete(view) = &initial.decision else {
        panic!()
    };
    let write = initial.update.unwrap();
    assert_eq!(view["revision"], 8);
    assert!(view.get("internal").is_none());
    assert!(write.operation.is_none());
    assert_eq!(
        write.receipt["result"],
        json!({"state":"saved_incomplete","draft":write.draft})
    );
    let replay = plan(None, Some(&write.receipt), &References::default()).unwrap();
    assert!(replay.update.is_none());
    assert_eq!(replay.decision, initial.decision);
}

#[test]
fn one_snapshot_survives_acceptance_and_lost_acknowledgement() {
    let row = ready();
    let input = body();
    let command = Save::parse("w", &input).unwrap();
    assert_eq!(command.workflow_id(), "w");
    assert_eq!(command.operation_id(), "save");
    let plan1 = plan(Some(&row), None, &References::default()).unwrap();
    let Decision::Accepted(accepted) = &plan1.decision else {
        panic!()
    };
    assert_eq!(accepted.operation_id(), "save");
    assert_eq!(accepted.snapshot(), &row);
    let write = plan1.update.unwrap();
    assert_eq!(write.operation.as_ref(), Some(&write.receipt["result"]));
    assert_eq!(write.draft["state"], "accepted");
    assert_eq!(write.draft["revision"], 8);
    assert!(write.draft.get("review").is_none());
    assert_eq!(write.draft["operationIds"], json!(["first", "save"]));
    let again = plan(
        Some(&write.draft),
        Some(&write.receipt),
        &References::default(),
    )
    .unwrap();
    assert_eq!(again.decision, plan1.decision);
    assert!(again.update.is_none());
    assert_eq!(
        plan(Some(&write.draft), None, &References::default())
            .unwrap_err()
            .status,
        409
    );
}

#[test]
fn a_mismatched_receipt_cannot_authorize_assembly() {
    let receipt = plan(Some(&ready()), None, &References::default())
        .unwrap()
        .update
        .unwrap()
        .receipt;
    for (pointer, value) in [
        ("/result/id", json!("other")),
        ("/result/state", json!("completed")),
        ("/result/createdAt", json!("")),
        ("/result/draft/state", json!("accepted")),
        ("/result/draft/revision", json!(8)),
        ("/result/draft/id", json!("other")),
        ("/result/draft/creatorId", json!("else")),
        ("/result/draft/tenantId", json!("else")),
        ("/result/draft/objects/0/state", json!("pending")),
        ("/result/draft/previews", json!([{"id":"broken"}])),
    ] {
        let mut bad = receipt.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            plan(None, Some(&bad), &References::default())
                .unwrap_err()
                .status,
            503,
            "{pointer}"
        );
    }
    let mut stale = receipt;
    stale["digest"] = json!("changed");
    assert_eq!(
        plan(None, Some(&stale), &References::default())
            .unwrap_err()
            .status,
        409
    );
}

#[test]
fn new_and_replayed_collections_require_live_manager_access() {
    let mut row = ready();
    row["arrangement"] = json!("collection");
    assert_eq!(
        plan(Some(&row), None, &References::default())
            .unwrap_err()
            .status,
        403
    );
    let refs = References {
        can_manage_collections: true,
        ..Default::default()
    };
    let saved = plan(Some(&row), None, &refs).unwrap().update.unwrap();
    assert_eq!(
        saved.draft["settings"]["structure"],
        json!({"collectionType":"gallery","order":"intake","cover":"first_eligible_image"})
    );
    assert_eq!(
        plan(None, Some(&saved.receipt), &References::default())
            .unwrap_err()
            .status,
        403
    );
}

#[test]
fn dependencies_are_bounded_by_the_saved_scope_and_version() {
    let mut row = ready();
    let target = json!({"kind":"work","id":"one","revision":5});
    row["units"] = json!([target, target]);
    let input = body();
    let cmd = Save::parse("w", &input).unwrap();
    let unit = Unit::Work("one".into());
    assert_eq!(
        cmd.dependencies(scope(), &row, false).unwrap(),
        [unit.clone()].into()
    );
    let mut refs = References::default();
    assert_eq!(plan(Some(&row), None, &refs).unwrap_err().status, 503);
    refs.units.insert(unit.clone(), None);
    assert_eq!(plan(Some(&row), None, &refs).unwrap_err().status, 404);
    for (creator, revision, status) in [("else", 5, 404), ("c", 6, 409), ("c", 5, 200)] {
        refs.units.insert(unit.clone(),Some(Snapshot{profile:json!({"tenantId":"tenant","creatorId":creator,"workId":"one","revision":revision}),ordered_ids:None}));
        let result = plan(Some(&row), None, &refs);
        assert_eq!(result.map_or_else(|e| e.status, |_| 200), status);
    }
    row["tenantId"] = json!("foreign");
    assert_eq!(
        cmd.dependencies(scope(), &row, true).unwrap_err().status,
        404
    );
}

#[test]
fn defaults_cannot_import_a_foreign_preset_or_a_hidden_setting() {
    let row = ready();
    let preset = json!({"creatorId":"c","id":"a","schemaVersion":1,"name":"Saved setup","revision":1,"archived":false,"isDefault":true,
    "applicability":{"arrangement":"work","media":"image"},"settings":row["settings"]});
    for (pointer, value) in [
        ("/creatorId", json!("other")),
        ("/settings", json!({"unrecognized":"private"})),
    ] {
        let mut bad = preset.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let result = Save::parse("w", &body()).unwrap().plan(
            scope(),
            State {
                draft: Some(&row),
                presets: &[bad],
                ..Default::default()
            },
            &References::default(),
            &row["settings"],
            NOW,
        );
        assert_eq!(result.unwrap_err().status, 503);
    }
}
