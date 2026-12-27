use serde_json::{Value, json};
use ubeeq_creator_works::{Error, Scope};

fn scope() -> Scope<'static> {
    Scope {
        tenant: "t",
        creator: "c",
        allowed: true,
    }
}
fn work(id: &str) -> Value {
    json!({"tenantId":"t","creatorId":"c","workId":id,"title":"Blue water","tags":["Green"],
        "slug":id,"revision":7,"createdAt":"then","status":"draft","extension":{"ok":true}})
}

#[test]
fn scope_and_duplicate_protection() {
    let w = work("one");
    let mut foreign = w.clone();
    foreign["tenantId"] = json!("other");
    let mut peer = w.clone();
    peer["creatorId"] = json!("other");
    let view = scope().inventory([&peer, &foreign]).unwrap();
    assert_eq!(view.get("one"), Err(Error::Missing));
    assert_eq!(view.create(&foreign), Err(Error::Denied));
    assert!(view.list("", true).unwrap().is_empty());
    assert!(matches!(
        scope().inventory([&w, &w]),
        Err(Error::InvalidRecord)
    ));
    assert!(matches!(
        Scope {
            allowed: false,
            ..scope()
        }
        .inventory([&w]),
        Err(Error::Denied)
    ));
}

#[test]
fn draft_cannot_overwrite_even_a_deleted_id() {
    let mut w = work("old");
    w["status"] = json!("deleted");
    w["deletedAt"] = json!("prior");
    let view = scope().inventory([&w]).unwrap();
    assert_eq!(view.create(&w), Err(Error::RevisionConflict));
    let mut other = w.clone();
    other["workId"] = json!("new");
    let result = view.create(&other).unwrap();
    assert_eq!(result.expected_revision, None);
    assert_eq!(result.work["status"], "draft");
    assert_eq!(result.work["slugHistory"], json!(["old"]));
    assert_eq!(result.work["revision"], 1);
    assert!(result.work.get("deletedAt").is_none());
}

#[test]
fn preserve_order_case_search_and_explicit_tombstones() {
    let a = work("b");
    let mut b = work("a");
    b["description"] = json!("MOON");
    let mut c = work("c");
    c["status"] = json!("deleted");
    let view = scope().inventory([&a, &b, &c]).unwrap();
    assert_eq!(view.list("\u{feff}  gREeN\u{a0}", false).unwrap(), [&a, &b]);
    assert_eq!(view.list("MOon", true).unwrap(), [&b]);
    assert_eq!(view.list(" water  ", true).unwrap(), [&a, &b, &c]);
    assert_eq!(view.get("c").unwrap(), &c);
}

#[test]
fn reacquire_history_on_restore_and_check_live_aliases() {
    let mut a = work("one");
    a["slugHistory"] = json!(["then", "one"]);
    a["status"] = json!("deleted");
    let mut b = work("two");
    b["slugHistory"] = json!(["then"]);
    b["status"] = json!("archived");
    let view = scope().inventory([&a, &b]).unwrap();
    let mut draft = a.clone();
    draft["slugHistory"] = json!([]);
    draft["status"] = json!("draft");
    assert_eq!(view.revise("one", &draft, "now"), Err(Error::SlugConflict));
    let mut c = work("three");
    c["slug"] = json!("then");
    assert_eq!(view.create(&c), Err(Error::SlugConflict));
}

#[test]
fn revision_owns_timestamps_and_keeps_extensions() {
    let mut w = work("one");
    w["slugHistory"] = json!(["x", "y", "x"]);
    let before = w.clone();
    let view = scope().inventory([&w]).unwrap();
    let mut proposed = w.clone();
    proposed["revision"] = json!(900);
    proposed["createdAt"] = json!("invalid");
    proposed["slugHistory"] = json!(["replacement"]);
    proposed["slug"] = json!("y");
    proposed["status"] = json!("archived");
    proposed["deletedAt"] = json!("wrong");
    let result = view.revise("one", &proposed, "now").unwrap();
    assert_eq!(result.expected_revision, Some(7));
    assert_eq!(result.work["revision"], 8);
    assert_eq!(result.work["createdAt"], "then");
    assert_eq!(result.work["updatedAt"], "now");
    assert_eq!(result.work["archivedAt"], "now");
    assert_eq!(result.work["slugHistory"], json!(["x", "y", "one"]));
    assert!(result.work.get("deletedAt").is_none());
    assert_eq!(result.work["extension"], w["extension"]);
    assert_eq!(w, before);
}

#[test]
fn fail_closed_on_identity_and_incomplete_history() {
    let mut w = work("one");
    for field in ["creatorId", "tenantId", "workId"] {
        let mut proposed = w.clone();
        proposed[field] = json!("other");
        assert_eq!(
            scope()
                .inventory([&w])
                .unwrap()
                .revise("one", &proposed, "now"),
            Err(Error::Immutable)
        );
    }
    for malformed in [
        json!({"slugHistory":[false]}),
        json!({"revision":9_007_199_254_740_991u64}),
        json!({"revision":-1}),
    ] {
        let mut bad = w.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(malformed.as_object().unwrap().clone());
        assert_eq!(
            scope().inventory([&bad]).unwrap().revise("one", &w, "now"),
            Err(Error::InvalidRecord)
        );
    }
    w["slugHistory"] = json!("lost");
    assert_eq!(
        scope().inventory([&w]).unwrap().create(&work("two")),
        Err(Error::InvalidRecord)
    );
}
