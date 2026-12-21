use serde_json::{Value, json};
use ubeeq_content_workflows::{Scope, commands::*};
use ubeeq_runtime_contracts::identity::encoded_len;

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
fn body() -> Value {
    json!({"operationId":"op","expectedRevision":7})
}
fn state(row: &Value) -> State<'_> {
    State {
        draft: Some(row),
        ..State::default()
    }
}
fn cancel(row: &Value) -> Result<Plan, Error> {
    Command::parse(Action::Cancel, "w", &body())?.plan(scope(), state(row), NOW)
}

#[test]
fn old_receipt_precedes_new_edits_but_must_identify_this_draft_and_command() {
    let old = cancel(&draft()).unwrap();
    let stored = old.update.unwrap();
    let input = body();
    let c = Command::parse(Action::Cancel, "w", &input).unwrap();
    assert_eq!(c.workflow_id(), "w");
    assert_eq!(c.operation_id(), "op");
    let mut newer = draft();
    newer["revision"] = json!(9);
    let replay = |r: &Value| {
        c.plan(
            scope(),
            State {
                receipt: Some(r),
                ..state(&newer)
            },
            NOW,
        )
    };
    let receipt = stored.receipt;
    let ret = replay(&receipt).unwrap();
    assert_eq!(ret.response, old.response);
    assert!(ret.update.is_none());
    for (key, foreign) in [
        ("tenantId", json!("other")),
        ("creatorId", json!("other")),
        ("id", json!("unrelated")),
        ("state", json!("draft")),
        ("revision", json!(7)),
        ("operationIds", json!(["different"])),
        ("review", json!({"id":"live"})),
    ] {
        let mut bad = receipt.clone();
        bad["result"][key] = foreign;
        assert_eq!(replay(&bad).unwrap_err().status, 503);
    }
    let mut collision = receipt.clone();
    collision["digest"] = json!("other");
    assert_eq!(replay(&collision).unwrap_err().status, 409);
}
#[test]
fn cancellation_preserves_unrecognized_record_fields_but_never_projects_them() {
    let mut row = draft();
    row["storageKey"] = json!("private");
    let plan = cancel(&row).unwrap();
    let stored = plan.update.unwrap();
    assert_eq!(stored.draft["storageKey"], "private");
    assert_eq!(stored.receipt["result"], stored.draft);
    assert!(plan.response.get("storageKey").is_none());
    assert!(plan.response.get("review").is_none());
    assert_eq!(plan.response["state"], "cancelled");
    assert_eq!(row["state"], "draft");
    assert_eq!(plan.response["revision"], 8);
    assert_eq!(plan.response["actorId"], "prior");
}
#[test]
fn compact_document_limit_counts_utf8_after_saving_and_removing_review() {
    let mut row = draft();
    row["extension"] = json!(["🌅", 1.0, 1e-6, -0.0, ""]);
    let len = encoded_len(&cancel(&row).unwrap().update.unwrap().draft);
    row["extension"][4] = json!("a".repeat(180_000 - len));
    assert_eq!(
        encoded_len(&cancel(&row).unwrap().update.unwrap().draft),
        180_000
    );
    row["extension"][4] = json!("a".repeat(180_001 - len));
    assert_eq!(cancel(&row).unwrap_err().code, "invalid_input");
}

#[test]
fn reviewed_preset_requires_a_version_and_a_trustworthy_inventory() {
    assert_eq!(
        Command::parse(Action::ApplyReviewedPreset, "w", &body())
            .unwrap_err()
            .status,
        400
    );
    let mut row = draft();
    row["units"] = json!([{"id":"one","kind":"work","revision":1}]);
    let properties = json!({"id":"p","schemaVersion":1,"revision":3,"creatorId":"c",
        "archived":false,"isDefault":true,"name":"General",
        "applicability":{"arrangement":"work","media":"any"},"settings":row["settings"]});
    let reviewed = json!({"expectedRevision":7,"expectedPresetRevision":3,"operationId":"apply","presetId":"p"});
    let c = Command::parse(Action::ApplyReviewedPreset, "w", &reviewed).unwrap();
    let presets = [properties.clone()];
    let unloaded = State {
        presets: &presets,
        ..state(&row)
    };
    assert_eq!(c.plan(scope(), unloaded, NOW).unwrap_err().status, 503);
    let plan = |items: &[Value]| {
        c.plan(
            scope(),
            State {
                work_media: [("one".into(), None)].into_iter().collect(),
                presets: items,
                ..state(&row)
            },
            NOW,
        )
    };
    let ok = plan(&presets).unwrap();
    assert_eq!(ok.response["preset"]["revision"], 3);
    assert!(ok.response.get("review").is_none());
    assert_eq!(
        plan(&[properties.clone(), properties.clone()])
            .unwrap_err()
            .status,
        503
    );
    for key in ["tenantId", "creatorId"] {
        let mut foreign = properties.clone();
        foreign[key] = json!("other");
        assert_eq!(plan(&[foreign]).unwrap_err().status, 503);
    }
    for key in ["releaseTime", "offerId", "accessToken"] {
        let mut unsafe_preset = properties.clone();
        unsafe_preset["settings"][key] = json!("private");
        assert_eq!(plan(&[unsafe_preset]).unwrap_err().status, 503);
    }
}

fn volume_draft() -> Value {
    let mut d = draft();
    let volume = json!({"kind":"collection","id":"same","revision":2});
    d["entry"] = json!({"intent":"add","target":volume});
    d["units"] = json!([{"kind":"work","id":"same","revision":1},volume]);
    d["changes"] = json!({"id":"change","state":"applied","target":volume,"additions":["new","second"],"orderedIds":["old"],"replacements":[]});
    d
}
fn sources() -> References {
    References{can_manage_collections:true,units:[
       (Unit::Work("same".into()),Some(Snapshot{
          profile:json!({"tenantId":"tenant","creatorId":"c","workId":"same","revision":9}),ordered_ids:None})),
       (Unit::Collection("same".into()),Some(Snapshot{
          profile:json!({"tenantId":"tenant","creatorId":"c","collectionId":"same","revision":17}),
          ordered_ids:Some(vec!["second".into(),"first".into(),"second".into()])})),
    ].into()}
}

#[test]
fn refresh_resolves_each_typed_target_once_and_keeps_first_occurrence_order() {
    let input = body();
    let command = Command::refresh("w", &input).unwrap();
    let row = volume_draft();
    let needs = command.dependencies(scope(), &row, true).unwrap();
    assert_eq!(needs.len(), 2);
    assert_eq!(needs[&Unit::Work("same".into())], Dependency::Revision);
    assert_eq!(
        needs[&Unit::Collection("same".into())],
        Dependency::RevisionAndOrder
    );
    let stored = command
        .plan_refresh(scope(), state(&row), NOW, &sources())
        .unwrap()
        .update
        .unwrap();
    assert_eq!(stored.draft["units"][0]["revision"], 9);
    assert_eq!(stored.draft["entry"]["target"]["revision"], 17);
    assert_eq!(stored.draft["changes"]["target"]["revision"], 17);
    assert_eq!(
        stored.draft["changes"]["orderedIds"],
        json!(["second", "first", "new"])
    );
    assert_eq!(row, volume_draft());
    let denied = command.dependencies(scope(), &row, false).unwrap_err();
    assert_eq!(denied.status, 403);
    let mut older = row.clone();
    older["revision"] = json!(6);
    assert_eq!(
        command
            .dependencies(scope(), &older, true)
            .unwrap_err()
            .status,
        409
    );
}

#[test]
fn absence_scope_and_unobserved_order_cannot_be_confused() {
    let input = body();
    let cmd = Command::refresh("w", &input).unwrap();
    let row = volume_draft();
    let reject = |observed: &References| {
        cmd.plan_refresh(scope(), state(&row), NOW, observed)
            .unwrap_err()
            .status
    };
    let key = Unit::Collection("same".into());
    let mut observed = sources();
    observed.units.remove(&key);
    assert_eq!(reject(&observed), 503);
    observed.units.insert(key.clone(), None);
    assert_eq!(reject(&observed), 404);
    let mut observed = sources();
    observed
        .units
        .get_mut(&key)
        .unwrap()
        .as_mut()
        .unwrap()
        .ordered_ids = None;
    assert_eq!(reject(&observed), 503);
    for (field, status) in [("collectionId", 503), ("tenantId", 404), ("creatorId", 404)] {
        let mut observed = sources();
        observed
            .units
            .get_mut(&key)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile[field] = json!("foreign");
        assert_eq!(reject(&observed), status);
    }
    let mut observed = sources();
    observed.can_manage_collections = false;
    assert_eq!(reject(&observed), 403);
    assert!(cmd.plan(scope(), state(&row), NOW).is_err());
}

#[test]
fn refresh_receipt_checks_current_role_and_never_reopens_its_references() {
    let input = body();
    let cmd = Command::refresh("w", &input).unwrap();
    let row = volume_draft();
    let plan = cmd
        .plan_refresh(scope(), state(&row), NOW, &sources())
        .unwrap();
    let receipt = plan.update.unwrap().receipt;
    let replay = |r: &Value, manager| {
        cmd.plan_refresh(
            scope(),
            State {
                receipt: Some(r),
                ..State::default()
            },
            NOW,
            &References {
                can_manage_collections: manager,
                ..Default::default()
            },
        )
    };
    assert_eq!(replay(&receipt, false).unwrap_err().status, 403);
    let prior = replay(&receipt, true).unwrap();
    assert_eq!(prior.response, plan.response);
    assert!(prior.update.is_none());
    let mut inconsistent = receipt.clone();
    inconsistent["result"]["changes"]["target"]["revision"] = json!(92);
    assert_eq!(replay(&inconsistent, true).unwrap_err().status, 503);
    let mut stale = receipt.clone();
    stale["result"]["changes"]["state"] = json!("applied");
    assert_eq!(replay(&stale, true).unwrap_err().status, 503);
    let mut exposed = receipt.clone();
    exposed["result"]["previews"] = json!([{"representationIds":["stale"]}]);
    assert_eq!(replay(&exposed, true).unwrap_err().status, 503);
}
