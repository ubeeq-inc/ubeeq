use serde_json::{Value, json};
use ubeeq_collection_release::plans::history::{CURSOR_ERROR, History, SIZE_ERROR};

// Generated independently with JSON.stringify, the runtime identity and
// Buffer.toString("base64url") for the second selected delivery below.
const TOKEN: &str = "eyJmaW5nZXJwcmludCI6ImRmN2FmZDc1ZjkyZTY1MzJmMDg4ODkwZThiNmVhMGRmZTU5YTA0OThmOGJmNjc3ZTFiMzY5Nzc4NGE3Y2QyYTAiLCJhZnRlciI6IjIwMjYtMDUtMDJUMDA6MDA6MDAuMDAwWjpnb25lIn0";

fn observed(id: &str, day: u8) -> Value {
    json!({"communityDeliveryId":id,"createdAt":format!("2026-05-{day:02}T00:00:00.000Z")})
}

fn live(id: &str, day: u8) -> Value {
    let mut row = observed(id, day);
    row["tenantId"] = json!("tenant");
    row["creatorIdentityId"] = json!("writer");
    row["status"] = json!("sent");
    row["privateNote"] = json!("private");
    row["orchestration"] = json!({"generation":3,"contentRevision":5,"lease":"private"});
    row["remoteUrl"] = json!("https://social.example.test/post?access_token=private");
    row
}

fn sample(after: Option<&str>) -> History<'static> {
    let mut history = History::new("tenant", "writer", "plan", Some(2), after).unwrap();
    history.observe(&live("old", 4)).unwrap();
    history.observe(&live("new", 3)).unwrap();
    history.observe(&observed("gone", 2)).unwrap();
    history.observe(&observed("gone", 2)).unwrap();
    history.observe(&observed("old", 1)).unwrap();
    history
}

#[test]
fn a_missing_delivery_consumes_its_position_and_a_duplicate_only_counts_once() {
    let page = sample(None).page();
    assert_eq!(page.ids(), ["new", "gone"]);
    let out = page.render(&[Some(live("new", 3)), None]).unwrap();
    assert_eq!(
        out,
        json!({"total":3,"nextCursor":TOKEN,"items":[{
            "communityDeliveryId":"new","createdAt":"2026-05-03T00:00:00.000Z","status":"sent","generation":3,"contentRevision":5
        }]})
    );
    let rest = sample(Some(TOKEN)).page();
    assert_eq!(rest.ids(), ["old"]);
    let mut row = live("old", 4);
    row["remoteUrl"] = json!("https://social.example.test/post/42");
    let last = rest.render(&[Some(row)]).unwrap();
    assert_eq!(last["total"], 3);
    assert!(last.get("nextCursor").is_none());
    assert_eq!(
        last["items"][0]["remoteUrl"],
        "https://social.example.test/post/42"
    );
    assert_eq!(last["items"][0]["createdAt"], "2026-05-04T00:00:00.000Z");
    assert!(!last.to_string().contains("private"));
}

#[test]
fn reject_cursor_substitution_and_invalid_bounds() {
    for (t, c, p, size) in [
        ("else", "writer", "plan", 2),
        ("tenant", "else", "plan", 2),
        ("tenant", "writer", "else", 2),
        ("tenant", "writer", "plan", 3),
    ] {
        assert_eq!(
            History::new(t, c, p, Some(size), Some(TOKEN))
                .err()
                .unwrap()
                .message,
            CURSOR_ERROR
        );
    }
    for cursor in ["bad", "W10", &"x".repeat(4097)] {
        assert_eq!(
            History::new("tenant", "writer", "plan", Some(2), Some(cursor))
                .err()
                .unwrap()
                .message,
            CURSOR_ERROR
        );
    }
    for n in [0, 101, usize::MAX] {
        assert_eq!(
            History::new("t", "c", "p", Some(n), None)
                .err()
                .unwrap()
                .message,
            SIZE_ERROR
        );
    }
    assert!(History::new("", "c", "p", Some(2), None).is_err());
    assert!(History::new("tenant", "writer", " plan", None, None).is_err());
}

#[test]
fn refuse_unbound_live_data_and_malformed_observations() {
    let mut history = sample(None);
    for value in [
        json!({}),
        observed("", 1),
        observed("broken", 35),
        json!({"communityDeliveryId":"d","createdAt":true}),
    ] {
        assert!(history.observe(&value).is_err());
    }
    let mut other = live("new", 3);
    other["tenantId"] = json!("other");
    assert!(history.observe(&other).is_err());
    let page = history.page();
    assert!(page.render(&[]).is_err());
    assert!(page.render(&[Some(observed("new", 3)), None]).is_err());
    for (field, value) in [
        ("tenantId", json!("else")),
        ("creatorIdentityId", json!("else")),
        ("creatorId", json!("else")),
        ("communityDeliveryId", json!("gone")),
        ("provider", json!({"secret":"private"})),
        ("errorCode", json!(false)),
        ("orchestration", json!({"generation":["private"]})),
    ] {
        let mut row = live("new", 3);
        row[field] = value;
        assert!(page.render(&[Some(row), None]).is_err(), "{field}");
    }
    let missing = page.render(&[None, None]).unwrap();
    assert_eq!(missing, json!({"items":[],"total":3,"nextCursor":TOKEN}));
}

#[test]
fn compare_utf16_keys_and_resume_in_the_middle_of_a_tie() {
    let mut q = History::new("t", "c", "p", Some(1), None).unwrap();
    for id in ["A", "😀", "\u{e000}"] {
        q.observe(&observed(id, 1)).unwrap();
    }
    let first = q.page();
    assert_eq!(first.ids(), ["\u{e000}"]);
    let body = first.render(&[None]).unwrap();
    let mut next = History::new("t", "c", "p", Some(1), body["nextCursor"].as_str()).unwrap();
    for id in ["A", "\u{e000}", "😀"] {
        next.observe(&observed(id, 1)).unwrap();
    }
    assert_eq!(next.page().ids(), ["😀"]);
}

#[test]
fn default_page_size_is_fifty_and_a_blank_cursor_starts_at_the_beginning() {
    let mut q = History::new("t", "c", "p", None, Some("")).unwrap();
    for i in 0..51 {
        q.observe(&observed(&format!("entry-{i:02}"), 1)).unwrap();
    }
    let page = q.page();
    assert_eq!(page.ids().len(), 50);
    assert_eq!(page.ids()[0], "entry-50");
    let empty = History::new("t", "c", "p", Some(100), None).unwrap().page();
    assert_eq!(empty.render(&[]).unwrap(), json!({"items":[],"total":0}));
}
