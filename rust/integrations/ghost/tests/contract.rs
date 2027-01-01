use serde_json::json;
use ubeeq_ghost_snapshots::EditablePublication;

fn fixture() -> EditablePublication {
    serde_json::from_value(json!({
        "title":"Test","lexical":"{}", "visibility":"paid","tags":["red","blue"],
        "canonicalUrlPolicy":"", "status":"scheduled", "idempotencyKey":"sentinel",
        "updatedAt":"2026-11-21T10:20:30Z", "lastError":"sensitive",
    }))
    .unwrap()
}

#[test]
fn preserves_defaults_field_order_and_the_stored_hash() {
    let item = fixture();
    assert_eq!(
        item.snapshot(),
        json!({
            "title":"Test","slug":"","excerpt":"","lexical":"{}","visibility":"paid","tags":["red","blue"],
            "scheduledAt":"","featureImageAssetId":"","canonicalUrlPolicy":"ghost","canonicalUrl":""
        })
    );
    assert_eq!(
        item.publication_hash(),
        "f43cb861ba68017a3157c8c0f744ecbdf3ac5ed0b42c78b4522c16e800baf85a"
    );
}

#[test]
fn tag_order_and_duplicates_affect_the_fingerprint() {
    let mut item = fixture();
    let hash = item.publication_hash();
    item.tags.reverse();
    assert_ne!(hash, item.publication_hash());
    item.tags.reverse();
    item.tags.push("red".into());
    assert_ne!(hash, item.publication_hash());
}

#[test]
fn explicit_policy_and_optional_fields_survive_without_volatile_metadata() {
    let mut item = fixture();
    item.scheduled_at = Some("2026-03-09T12:10:09Z".into());
    item.feature_image_asset_id = Some("cover".into());
    item.canonical_url_policy = Some("caller-policy".into());
    let snapshot = item.snapshot();
    assert_eq!(snapshot["scheduledAt"], "2026-03-09T12:10:09Z");
    assert_eq!(snapshot["featureImageAssetId"], "cover");
    assert_eq!(snapshot["canonicalUrlPolicy"], "caller-policy");
    assert_eq!(snapshot.as_object().unwrap().len(), 10);
    let roundtrip: EditablePublication = serde_json::from_value(snapshot).unwrap();
    assert_eq!(item.publication_hash(), roundtrip.publication_hash());
}

#[test]
fn missing_or_unknown_visibility_never_defaults_to_public() {
    for invalid in [json!(null), json!("all"), json!("subscribers")] {
        assert!(
            serde_json::from_value::<EditablePublication>(json!({
                "title":"Test","tags":[],"lexical":"{}","visibility":invalid
            }))
            .is_err()
        );
    }
    assert!(
        serde_json::from_value::<EditablePublication>(
            json!({"title":"Test","tags":[],"lexical":"{}"})
        )
        .is_err()
    );
}
