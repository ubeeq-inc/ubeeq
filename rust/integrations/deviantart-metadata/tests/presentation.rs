use serde_json::json;
use ubeeq_deviantart_metadata::gallery::presentation::{Request, Upload};
const UUID: &str = "00000000-1111-2222-3333-ABCDEF012345";

#[test]
fn fixed_forms_are_distinct_from_ordering_works_or_publishing_a_draft() {
    let cover = Request::cover("album_1", UUID).unwrap();
    assert_eq!(
        cover.url(),
        "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update"
    );
    assert_eq!(
        cover.form(),
        format!("folderid=album_1&cover_deviationid={UUID}")
    );
    cover
        .confirm(
            200,
            &json!({"success":true,"folderid":"album_1","cover_deviationid":UUID}),
        )
        .unwrap();
    let first = Request::position("folder-2", 0).unwrap();
    assert_eq!(
        first.url(),
        "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update_order"
    );
    assert_eq!(first.form(), "folderid=folder-2&position=0");
    first
        .confirm(200, &json!({"success":true,"position":0}))
        .unwrap();
    Request::position("f", 1)
        .unwrap()
        .confirm(200, &json!({"success":true}))
        .unwrap();
}

#[test]
fn invalid_targets_stop_before_a_write() {
    for target in ["", " x", "../x", "f?a=1", "a&folderid=b", &"x".repeat(201)] {
        assert!(Request::cover(target, UUID).is_err());
        assert!(Request::position(target, 0).is_err());
    }
    for id in ["123", "stash:1", "00000000-1111-2222-3333-ABCDEF01234G", ""] {
        assert!(Request::cover("f", id).is_err());
    }
    assert!(Request::position("f", 9_007_199_254_740_992).is_err());
}

#[test]
fn unanswered_or_contradictory_writes_stay_unresolved() {
    for (status, reply) in [
        (503, json!({"success":true})),
        (204, json!({})),
        (200, json!(null)),
        (200, json!({"status":"success"})),
        (200, json!({"success":"true"})),
        (200, json!({"success":true,"status":"error"})),
        (200, json!({"success":true,"error_code":2})),
        (200, json!({"success":true,"folderid":"other"})),
        (200, json!({"success":true,"position":false})),
        (200, json!({"success":true,"position":1})),
    ] {
        assert_eq!(
            Request::position("f", 0)
                .unwrap()
                .confirm(status, &reply)
                .unwrap_err()
                .code,
            "reconciliation_required"
        );
    }
    assert!(
        Request::cover("f", UUID)
            .unwrap()
            .confirm(
                200,
                &json!({"success":true, "cover_deviationid":"different"})
            )
            .is_err()
    );
}

#[test]
fn exact_upload_identity_survives_a_missing_or_invalid_uuid() {
    let receipt = Upload::observe(
        200,
        &json!({"itemid":"9007199254741001","deviationid":UUID}),
    )
    .unwrap();
    assert_eq!(receipt.item_id, "9007199254741001");
    assert_eq!(receipt.deviation_id.as_deref(), Some(UUID));
    for row in [
        json!({"id":12}),
        json!({"itemid":"12","deviationid":"bad"}),
        json!({"id":"12","url":"https://example.invalid"}),
    ] {
        assert_eq!(
            Upload::observe(200, &row).unwrap(),
            Upload {
                item_id: "12".into(),
                deviation_id: None
            }
        );
    }
    for row in [
        json!({}),
        json!({"itemid":0}),
        json!({"itemid":"001"}),
        json!({"itemid":-3}),
        json!({"itemid":1.5}),
        json!({"itemid":"bad","id":1}),
        json!({"itemid":42,"error":"no"}),
    ] {
        assert!(Upload::observe(200, &row).is_err());
    }
    assert!(Upload::observe(429, &json!({"itemid":"45"})).is_err());
}
