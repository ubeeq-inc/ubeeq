use serde_json::{Value, json};
use ubeeq_content_workflows::{
    Scope,
    commands::{Error, State, WorkMedia, presets::*},
};

const NOW: &str = "2026-02-21T02:03:04.000Z";
fn draft() -> Value {
    json!({"id":"w","tenantId":"tenant","creatorId":"c","schemaVersion":1,"revision":7,
        "title":"Private draft","arrangement":"work","entry":{"intent":"work","target":{"id":"asset","kind":"work","revision":1}},
        "units":[{"kind":"work","id":"asset","revision":1}],"objects":[],
        "settings":{"access":"private","discovery":false,"preview":"none",
            "previewWatermark":true,"previewMaxWidth":1600,"publishDestinations":[],
            "announce":{"mode":"draft","destinationIds":[],"delayMs":0}}})
}
fn scope() -> Scope<'static> {
    Scope::new("tenant", "c").unwrap()
}
fn body() -> Value {
    json!({"operationId":"op","expectedRevision":7,"preset":{"name":"Pattern","isDefault":true}})
}
fn state(row: &Value) -> State<'_> {
    let mut state = State {
        draft: Some(row),
        ..Default::default()
    };
    state.work_media.insert("asset".into(), None);
    state
}
fn seed() -> Capture<'static> {
    Capture {
        preset_id: "p",
        setup: Some(WorkSetup {
            tenant_id: "tenant",
            creator_id: "c",
            work_id: "asset",
            settings: None,
        }),
    }
}
fn capture(state: State<'_>, c: Capture<'_>) -> Result<PresetPlan, Error> {
    PresetCommand::parse(Operation::Capture, "w", &body())?.plan(scope(), state, NOW, Some(c))
}
fn original() -> PresetPlan {
    capture(state(&draft()), seed()).unwrap()
}

#[test]
fn scope_and_missing_snapshot_are_distinct() {
    let row = draft();
    for key in ["creatorId", "tenantId", "id"] {
        let mut other = row.clone();
        other[key] = json!("other");
        assert_eq!(capture(state(&other), seed()).unwrap_err().status, 404);
    }
    let missing = State {
        draft: Some(&row),
        ..Default::default()
    };
    assert_eq!(capture(missing, seed()).unwrap_err().status, 503);
    assert!(
        capture(
            state(&row),
            Capture {
                preset_id: "p",
                setup: None
            }
        )
        .is_err()
    );
    assert_eq!(original().response["applicability"]["media"], "any");
}
#[test]
fn work_and_profile_are_one_guarded_dependency() {
    let row = draft();
    let profile = json!({"profile":{"shared":{"tags":["origin"]},"overrides":[]}});
    let work = Some(WorkMedia {
        kind: "image".into(),
        gallery_components: vec![],
    });
    for (tenant_id, creator_id, work_id, settings, ok) in [
        ("wrong", "c", "asset", Some(&profile), false),
        ("tenant", "wrong", "asset", Some(&profile), false),
        ("tenant", "c", "other", Some(&profile), false),
        ("tenant", "c", "asset", None, false),
        ("tenant", "c", "asset", Some(&profile), true),
    ] {
        let mut st = state(&row);
        st.work_media.insert("asset".into(), work.clone());
        let c = Capture {
            preset_id: "p",
            setup: Some(WorkSetup {
                tenant_id,
                creator_id,
                work_id,
                settings,
            }),
        };
        assert_eq!(capture(st, c).is_ok(), ok)
    }
}
#[test]
fn replay_skips_all_new_decisions_but_checks_the_stored_payload() {
    let first = original();
    let receipt = first.update.unwrap().receipt;
    let body = body();
    let cmd = PresetCommand::parse(Operation::Capture, "w", &body).unwrap();
    assert_eq!(cmd.workflow_id(), Some("w"));
    assert_eq!(cmd.operation_id(), "op");
    let replay = |r: &Value| {
        cmd.plan(
            scope(),
            State {
                receipt: Some(r),
                ..Default::default()
            },
            NOW,
            None,
        )
    };
    assert_eq!(
        replay(&receipt).unwrap(),
        PresetPlan {
            response: first.response,
            update: None
        }
    );
    for (key, value) in [
        ("creatorId", json!("other")),
        ("tenantId", json!("other")),
        ("revision", json!(2)),
        ("id", json!("p:2")),
    ] {
        let mut wrong = receipt.clone();
        wrong["result"][key] = value;
        assert_eq!(replay(&wrong).unwrap_err().status, 503);
    }
    let mut wrong = receipt.clone();
    wrong["result"]["settings"]["announce"]["media"] =
        json!({"mode":"managed_previews","assets":[{"assetId":"private"}]});
    assert_eq!(replay(&wrong).unwrap_err().status, 503);
}
#[test]
fn refuse_existing_id_cross_scope_and_duplicate_rows_before_writing_history() {
    let row = draft();
    let old = original().response;
    let mut foreign = old.clone();
    foreign["creatorId"] = json!("other");
    let mut wrong = old.clone();
    wrong["id"] = json!("x");
    wrong["tenantId"] = json!("elsewhere");
    let mut same = old.clone();
    same["id"] = json!("q");
    for presets in [
        vec![old],
        vec![wrong],
        vec![foreign],
        vec![same.clone(), same],
    ] {
        let st = State {
            presets: &presets,
            ..state(&row)
        };
        assert_eq!(capture(st, seed()).unwrap_err().status, 503)
    }
}
#[test]
fn demotion_preserves_the_old_version_and_never_reuses_a_revision() {
    let row = draft();
    let mut prior = original().response;
    prior["id"] = json!("other");
    let run = |p: &Value| {
        capture(
            State {
                presets: std::slice::from_ref(p),
                ..state(&row)
            },
            seed(),
        )
    };
    let versions = run(&prior).unwrap().update.unwrap().versions;
    assert_eq!(versions.len(), 2);
    assert_eq!(prior["isDefault"], true);
    assert_eq!(versions[0]["isDefault"], false);
    assert_eq!(versions[0]["revision"], 2);
    prior["revision"] = json!(9_007_199_254_740_991u64);
    assert_eq!(run(&prior).unwrap_err().status, 503)
}
#[test]
fn reject_malformed_and_secret_bearing_template_overrides() {
    for block in [
        json!({"type":"paragraph","id":"wrong"}),
        json!({"type":"paragraph","id":"b","access_token":"forbidden"}),
        json!({"type":"paragraph","id":"b","items":[{"assetId":"private"}]}),
    ] {
        let mut row = draft();
        row["settings"]["announce"]["template"] = json!({"blocks":[],"destinationCustomizations":{"feed":{"blockOverrides":{"b":block}}}});
        let error = capture(state(&row), seed()).unwrap_err();
        assert_eq!(error.status, 503);
        assert!(!error.message.contains("forbidden"));
    }
}
#[test]
fn invalid_dependencies_cannot_address_storage_keys() {
    let patch = json!({"operationId":"op","expectedRevision":1,"patch":{"workflowId":"x:draft","workflowRevision":7}});
    let command = PresetCommand::parse(Operation::Revise, "p", &patch).unwrap();
    assert_eq!(command.workflow_id(), None);
    let presets = [original().response];
    let result = command.plan(
        scope(),
        State {
            presets: &presets,
            ..Default::default()
        },
        NOW,
        None,
    );
    assert_eq!(result.unwrap_err().status, 404);
    assert!(PresetCommand::parse(Operation::Capture, "x:draft", &body()).is_err())
}
