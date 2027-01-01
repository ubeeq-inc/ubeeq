use serde_json::{Value, json};
use ubeeq_deviantart_metadata::order::{
    Checkpoint, Kind, Next,
    wire::{MoveRequest, PageRequest},
};

fn members() -> Vec<String> {
    vec!["A-a".into(), "B-b".into()]
}
fn initial() -> Checkpoint {
    Checkpoint::start(members()).unwrap()
}
fn request(checkpoint: Checkpoint) -> PageRequest {
    PageRequest::new(checkpoint, "F-1", "art-1", 439).unwrap()
}
fn done() -> Value {
    json!({"results":[{"deviationid":"a-A"},{"uuid":"B-b"}],"has_more":false})
}
fn planned() -> Checkpoint {
    request(initial())
        .observe(
            200,
            &json!({"results":[{"deviationid":"B-b"},{"id":"A-a"}],"has_more":false}),
        )
        .unwrap()
}
fn movement() -> MoveRequest {
    MoveRequest::new(planned().begin_move().unwrap(), "F-1").unwrap()
}

#[test]
fn a_saved_cursor_cannot_skip_unobserved_positions() {
    let first = initial().page(&["x".into()], Some("4".into())).unwrap();
    let saved = serde_json::to_value(first).unwrap();
    let resumed = Checkpoint::resume(&saved, &members()).unwrap();
    assert!(matches!(PageRequest::new(resumed,"F-1","artist",123),
        Err(e) if e.code==Kind::ReconciliationRequired));
    let moving = movement().confirm(200, &json!({"success":true})).unwrap();
    let check = moving.page(&["A-a".into()], Some("4".into())).unwrap();
    assert!(matches!(PageRequest::new(check,"F-1","artist",456),
        Err(e) if e.code==Kind::ReconciliationRequired));
}

#[test]
fn cursor_follows_a_whole_page_then_verification_begins_at_zero() {
    let first = request(initial());
    assert_eq!(
        first.url().as_str(),
        "https://www.deviantart.com/api/v1/oauth2/gallery/F-1?username=art-1&mature_content=true&offset=0&limit=24&with_session=true&_=439"
    );
    let page = json!({"deviations":[{"deviationid":"b-b"}],"has_more":true,"next_offset":"1"});
    let next = request(first.observe(200, &page).unwrap());
    assert!(next.url().as_str().contains("offset=1&"));
    let plan = next
        .observe(200, &json!({"items":[{"id":"A-a"}],"has_more":false}))
        .unwrap();
    assert!(PageRequest::new(plan, "F-1", "art-1", 440).is_err());
    let action = movement();
    assert_eq!(
        action.url(),
        "https://www.deviantart.com/api/v1/oauth2/gallery/folders/update_deviation_order"
    );
    assert_eq!(action.form(), "folderid=F-1&deviationid=A-a&position=0");
    let saved = serde_json::to_value(action.checkpoint()).unwrap();
    assert_eq!(saved["safe"], false);
    let check = action.confirm(200, &json!({"success":true})).unwrap();
    let fresh = PageRequest::new(check, "F-1", "art-1", 441).unwrap();
    assert!(
        fresh
            .url()
            .as_str()
            .ends_with("offset=0&limit=24&with_session=true&_=441")
    );
    let observed = fresh.observe(200, &done()).unwrap();
    assert_eq!(observed.next_action().unwrap(), Next::Verified { moves: 1 });
}

#[test]
fn reads_and_moves_have_fixed_origins_and_cannot_embed_a_query_or_path() {
    for value in [
        "",
        " ",
        "%2e%2e",
        "a/b",
        "a?x=y",
        "..",
        "a\n",
        "http://example.invalid",
        "a#b",
        "a\\b",
        &"a".repeat(201),
    ] {
        assert!(PageRequest::new(initial(), value, "artist", 4).is_err());
        assert!(PageRequest::new(initial(), "F", value, 4).is_err());
        assert!(MoveRequest::new(planned().begin_move().unwrap(), value).is_err());
    }
    let invalid = Checkpoint::start(vec!["b&x=1".into(), "a".into()])
        .unwrap()
        .page(&["a".into(), "b&x=1".into()], None)
        .unwrap();
    assert!(MoveRequest::new(invalid.begin_move().unwrap(), "F").is_err());
}

#[test]
fn reject_partial_members_or_gaps_without_advancing_the_model() {
    let rows: Vec<_> = (0..25).map(|i| json!({"id":i.to_string()})).collect();
    for body in [
        json!(null),
        json!({}),
        json!({"results":[{},{"id":"A-a"},{"id":"B-b"}]}),
        json!({"results":rows}),
        json!({"results":&rows[..24]}),
        json!({"results":[{"id":"b"},{"id":"B"}]}),
        json!({"results":[{"deviationid":"one","uuid":"two"}]}),
        json!({"results":[{"deviationid":"invalid?"}]}),
        json!({"items":[],"results":[]}),
        json!({"results":[],"has_more":true,"next_offset":1}),
        json!({"results":[{"id":"a"}],"has_more":true}),
        json!({"results":[{"id":"a"}],"has_more":"no idea"}),
        json!({"results":[{"id":"a"}],"has_more":true,"next_offset":2}),
        json!({"results":[{"id":"a"}],"has_more":true,"next_offset":"01"}),
        json!({"results":[{"id":"a"}],"has_more":true,"next_offset":0}),
        json!({"results":[{"id":"a"}],"has_more":true,"next_offset":-1}),
        json!({"results":[{"id":"a"}],"has_more":true,"next_offset":"1e0"}),
        json!({"results":[],"status":"error","error_description":"private field"}),
    ] {
        let error = request(initial()).observe(200, &body).unwrap_err();
        assert_eq!(error.code, Kind::InvalidResponse);
        assert!(!error.message.contains("private field"));
    }
    for code in [201, 206, 302, 401, 403, 429, 500] {
        assert_eq!(
            request(initial()).observe(code, &done()).unwrap_err().code,
            Kind::InvalidResponse
        );
    }
}

#[test]
fn a_lost_or_contradictory_acceptance_never_unlocks_a_second_move() {
    for (status, body) in [
        (200, json!({})),
        (202, json!({"success":true})),
        (301, json!({"success":true})),
        (429, json!({"success":true})),
        (500, json!({"status":"success"})),
        (200, json!({"success":false,"status":"success"})),
        (200, json!({"success":true,"status":"error"})),
        (200, json!({"success":"true"})),
        (200, json!({"success":true,"error":"private"})),
        (200, json!({"success":true,"error_code":11})),
        (200, json!({"success":true,"errors":["private"]})),
    ] {
        let action = movement();
        let saved = serde_json::to_value(action.checkpoint()).unwrap();
        let error = action.confirm(status, &body).unwrap_err();
        assert_eq!(error.code, Kind::ReconciliationRequired);
        assert!(!error.message.contains("private"));
        let recover = || Checkpoint::resume(&saved, &members()).unwrap();
        assert!(recover().begin_move().is_err());
        let changed =
            request(recover()).observe(200, &json!({"results":[{"id":"B-b"},{"id":"A-a"}]}));
        assert_eq!(changed.unwrap_err().code, Kind::ReconciliationRequired);
        let verified = request(recover()).observe(200, &done()).unwrap();
        assert_eq!(verified.next_action().unwrap(), Next::Verified { moves: 0 });
    }
    let known = movement()
        .confirm(200, &json!({"status":"success"}))
        .unwrap();
    assert!(matches!(known.next_action(), Ok(Next::Read { .. })));
}
