use serde_json::{Value, json};
use ubeeq_collection_metadata::*;
struct Fixed;
impl Context for Fixed {
    fn create_id(&mut self) -> String {
        "id".into()
    }
    fn now(&self) -> String {
        "2026-05-01T13:30:00.000Z".into()
    }
}
fn route(id: &str, endpoint: &str, role: &str, fields: Value) -> Value {
    json!({"id":id,"role":role,"endpoint":{"identity":endpoint,"kind":"platform"},
        "fields":fields,"lifecycle":"ACTIVE","revision":1})
}
#[test]
fn future_patch_cannot_replace_published_projection_or_edit_membership() {
    let original = json!({"title":"Public","memberCount":10,"status":"published","revision":12,"coverAssetId":"asset"});
    let edited =
        apply_native_metadata(&original, &json!({"title":"Draft","cover":null}), "first").unwrap();
    let later = apply_native_metadata(
        &edited,
        &json!({"title":"Latest","description":"New"}),
        "later",
    )
    .unwrap();
    assert_eq!(later["publicMetadata"], native_metadata(&original));
    assert_eq!(later["revision"], 14);
    assert_eq!(later["metadataRevision"], 2);
    assert_eq!(later["memberCount"], 10);
    assert!(later.get("coverAssetId").is_none());
    assert_eq!(
        apply_native_metadata(&later, &json!({"memberCount":100}), "any")
            .unwrap_err()
            .code,
        "unsupported_field"
    );
}
#[test]
fn formatting_and_media_clocks_do_not_manufacture_remote_changes() {
    let h = |v| field_hash(Field::Description, &v);
    assert_eq!(h(Value::Null), h(json!("")));
    assert_eq!(h(json!("café\nnext")), h(json!("cafe\u{301}\r\nnext")));
    let cover = |id, at| {
        field_hash(
            Field::Cover,
            &json!({"kind":"native","image":{"sourceKey":id,"updatedAt":at}}),
        )
    };
    assert_eq!(cover("x", 1), cover("x", 2));
    assert_ne!(cover("x", 1), cover("y", 1));
}
#[test]
fn changing_owner_cannot_displace_a_paused_writer_by_reusing_its_id() {
    let mut writer = route("c", "managed", "DESTINATION", json!(["title"]));
    writer["lifecycle"] = json!("PAUSED");
    let graph = reserve_metadata_route(&empty_graph(), "first", &writer, "space").unwrap();
    assert_eq!(
        reserve_metadata_route(&graph, "other", &writer, "space")
            .unwrap_err()
            .code,
        "stale_revision"
    );
    let second = route("d", "managed", "DESTINATION", json!(["title"]));
    assert_eq!(
        reserve_metadata_route(&graph, "other", &second, "space")
            .unwrap_err()
            .code,
        "destination_writer_exists"
    );
    writer["lifecycle"] = json!("DETACHED");
    let released = reserve_metadata_route(&graph, "first", &writer, "space").unwrap();
    assert!(reserve_metadata_route(&released, "other", &second, "space").is_ok());
}
#[test]
fn cycle_detection_is_iterative() {
    let routes:Vec<_>=(0..5000).map(|i|json!({"connectionId":format!("old-{i}"),"from":format!("native:t:{i}"),"to":format!("native:t:{}",i+1)})).collect();
    let writer = route("new", "native:t:0", "DESTINATION", json!(["cover"]));
    let graph = json!({"revision":4,"routes":routes});
    assert_eq!(
        reserve_metadata_route(&graph, "5000", &writer, "t")
            .unwrap_err()
            .code,
        "cycle_detected"
    );
}
#[test]
fn unavailable_value_is_omitted_and_a_foreign_snapshot_is_rejected() {
    let source = route("c", "blog", "SOURCE", json!(["title", "description"]));
    let c = json!({"title":"Local","description":"Private"});
    let mut fields = cells_from_values(&native_metadata(&c));
    fields["description"] = json!({"available":false,"reason":"insufficient scope"});
    let mut snapshot = metadata_snapshot(&mut Fixed, "blog", &fields, None).unwrap();
    assert!(snapshot["hashes"].get("description").is_none());
    let plan = |snap: &Value| {
        plan_metadata(
            &mut Fixed,
            &c,
            &source,
            snap,
            &json!({"revision":"1"}),
            "a",
            Direction::Incoming,
        )
    };
    assert_eq!(plan(&snapshot).unwrap()["changes"], json!([]));
    snapshot["endpointIdentity"] = json!("another");
    assert_eq!(plan(&snapshot).unwrap_err().code, "stale_revision");
}
#[test]
fn refusing_a_conflict_preserves_both_sides() {
    let mut writer = route("w", "remote", "DESTINATION", json!(["title"]));
    let caps = json!({"revision":"v2","fields":{"title":{"readable":true,"writable":true,"clearable":true}}});
    let c = json!({"title":"Next"});
    let fields = cells_from_values(&native_metadata(&json!({"title":"Direct edit"})));
    let observed = metadata_snapshot(&mut Fixed, "remote", &fields, None).unwrap();
    writer["baseline"] = json!({"title":{"hash":field_hash(Field::Title,&json!("Before"))}});
    let p = plan_metadata(
        &mut Fixed,
        &c,
        &writer,
        &observed,
        &caps,
        "owner",
        Direction::Outgoing,
    )
    .unwrap();
    assert_eq!(p["state"], "BLOCKED");
    assert_eq!(p["changes"][0]["previous"], "Direct edit");
    assert_eq!(p["changes"][0]["proposed"], "Next");
}
#[test]
fn removing_management_may_have_no_fields_but_copy_requires_a_selection() {
    let related = route("r", "blog", "RELATED", json!([]));
    let c = json!({"title":"Local"});
    let fields = cells_from_values(&native_metadata(&json!({"title":"Outside"})));
    let snapshot = metadata_snapshot(&mut Fixed, "blog", &fields, None).unwrap();
    let plan = |d| {
        plan_metadata(
            &mut Fixed,
            &c,
            &related,
            &snapshot,
            &json!({"revision":"1"}),
            "actor",
            d,
        )
    };
    assert_eq!(plan(Direction::Incoming).unwrap()["changes"], json!([]));
    assert_eq!(plan(Direction::Copy).unwrap_err().code, "invalid_request");
}
#[test]
fn counters_fail_closed_before_javascript_integer_precision_is_lost() {
    let c = json!({"title":"Old","revision":9007199254740991_u64});
    assert_eq!(
        apply_native_metadata(&c, &json!({"title":"New"}), "now")
            .unwrap_err()
            .code,
        "stale_revision"
    );
    assert!(validate_metadata_commit(&json!({"state":{"revision":1}})).is_err());
}
