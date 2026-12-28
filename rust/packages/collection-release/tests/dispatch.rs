use serde_json::{Value, json};
use ubeeq_collection_release::{
    capture::Scope,
    manifest,
    plans::PlanError,
    selection::{Source, Step},
};
use ubeeq_runtime_contracts::identity::fingerprint;

fn test_work(id: &str) -> Value {
    json!({"tenantId":"t","creatorId":"c","workId":id,"revision":8,"status":"draft"})
}

fn setup() -> Value {
    let mut v = json!({
        "collection":{"tenantId":"t","creatorId":"c","collectionId":"album","revision":2},
        "release":{"tenantId":"t","creatorId":"c","collectionId":"album","schemaVersion":1,"releaseId":"release",
            "collectionRevision":"2","actorId":"editor","state":"waiting","claimState":"reserved"},
        "operations":[
            {"kind":"native","workIds":["b","a"],"rowKeys":["one","two"],"visibility":"unlisted"},
            {"kind":"website","workIds":["a"],"rowKeys":["three"],"review":{"ownerId":"owner","websiteId":"site","planId":"plan","fingerprint":"review","publicationIds":["copy"]}}
        ],
        "dispatch":{"releaseId":"release","state":"pending","cursor":0},
        "requirements":[],
        "target":{"tenantId":"t","websiteId":"site","workspaceId":"owner","id":"target","accountId":"publisher","connectionId":"connection","serving":"active"}
    });
    for id in ["a", "b"] {
        v["requirements"].as_array_mut().unwrap().push(json!({
            "kind":"native","workId":id,"publicationId":format!("p-{id}"),"resultId":id,"collectionRevision":"1",
            "contentRevision":"8","required":true,"placementId":"album","audience":"public",
            "target":{"provider":"home","connectionId":"native:c","accountId":"c","targetId":"album","postType":"collection"}
        }));
    }
    v["requirements"].as_array_mut().unwrap().push(json!({
        "kind":"website","workId":"a","publicationId":"copy","resultId":"result","collectionRevision":"3",
        "contentRevision":"8","required":true,"placementId":"images","audience":"public","deploymentRevision":"d",
        "target":{"provider":"website","connectionId":"connection","accountId":"publisher","targetId":"target","postType":"gallery:images"}
    }));
    stage(&mut v);
    v
}
fn stage(v: &mut Value) {
    v["manifest"] = manifest::prepare(
        &json!({"tenantId":"t","creatorId":"c","collectionId":"album","releaseId":"release",
        "generation":1,"requirements":v["requirements"],"maximumChunkResults":1}),
    )
    .unwrap();
    v["release"]["manifest"] = v["manifest"]["reference"].clone();
    v["dispatch"]["operations"] = json!({"checksum":fingerprint(&v["operations"]),"chunks":1});
}
fn step(v: &Value) -> Result<Step, PlanError> {
    Scope {
        tenant: "t",
        creator: "c",
        collection: &v["collection"],
        native_provider: "home",
        native_destinations: &["home".into()],
    }
    .next_source(
        &v["release"],
        &v["dispatch"],
        &v["operations"],
        v["manifest"].clone(),
    )
}

#[test]
fn restarts_at_a_single_work_then_hands_off_the_whole_review() {
    let mut v = setup();
    let first = step(&v).unwrap();
    assert_eq!(step(&v).unwrap(), first);
    assert_eq!(first.actor_id, "editor");
    assert!(matches!(&first.source,Source::Native{visibility,..} if visibility=="unlisted"));
    assert_eq!(first.requirements()[0]["workId"], "b");
    assert_eq!(first.operation_key, "collection-release:release:0:0");
    assert_eq!(first.next["workCursor"], 1);
    assert_eq!(first.next["cursor"], 0);
    assert_eq!(first.next["operations"], v["dispatch"]["operations"]);
    v["dispatch"] = first.next;
    let second = step(&v).unwrap();
    assert_eq!(second.operation_key, "collection-release:release:0:1");
    assert_eq!(second.requirements()[0]["workId"], "a");
    assert!(second.next.get("workCursor").is_none());
    assert_eq!(second.next["cursor"], 1);
    v["dispatch"] = second.next;
    let last = step(&v).unwrap();
    assert_eq!(last.operation_key, "collection-release:release:1");
    assert!(
        matches!(&last.source,Source::Website{review,..} if review==&v["operations"][1]["review"])
    );
    assert_eq!(last.requirements().len(), 1);
    assert_eq!(last.requirements()[0]["publicationId"], "copy");
    assert_eq!(last.next["state"], "complete");
    assert_eq!(last.next["cursor"], 2);
    v["dispatch"] = last.next;
    assert!(step(&v).is_err());
}

#[test]
fn verify_exact_current_works_and_metadata_before_writing() {
    let next = step(&setup()).unwrap();
    let allowed = test_work("b");
    next.verify_works(&[&allowed]).unwrap();
    assert!(next.verify_works(&[]).is_err());
    assert!(next.verify_works(&[&allowed, &allowed]).is_err());
    for (key, value) in [
        ("tenantId", json!("x")),
        ("creatorId", json!("x")),
        ("workId", json!("a")),
        ("revision", json!(9)),
        ("revision", Value::Null),
        ("fieldMetadata", json!({})),
        ("status", json!("archived")),
        ("deletedAt", json!("now")),
    ] {
        let mut changed = allowed.clone();
        changed[key] = value;
        assert!(next.verify_works(&[&changed]).is_err(), "{key}");
    }
}

#[test]
fn stale_held_foreign_and_malformed_state_is_never_a_command() {
    for (path, value) in [
        ("/release/tenantId", json!("other")),
        ("/release/creatorId", json!("other")),
        ("/release/collectionId", json!("other")),
        ("/release/schemaVersion", json!(9)),
        ("/release/state", json!("cancelled")),
        ("/release/claimState", json!("waiting")),
        ("/release/actorId", json!("")),
        ("/release/releaseId", json!("other")),
        ("/release/collectionRevision", json!("1")),
        ("/dispatch/state", json!("held")),
        ("/dispatch/releaseId", json!("other")),
        ("/dispatch/cursor", json!(3)),
        ("/dispatch/cursor", json!(-1)),
        ("/dispatch/cursor", json!("0")),
        ("/dispatch/operations/checksum", json!("changed")),
        ("/collection/revision", json!(3)),
        ("/collection/creatorId", json!("other")),
        ("/collection/tenantId", json!("other")),
        ("/operations/0/visibility", json!("public")),
        ("/manifest/chunks/2/generation", json!(2)),
        ("/manifest/reference/resultCount", json!(1)),
    ] {
        let mut v = setup();
        *v.pointer_mut(path).unwrap() = value;
        assert!(step(&v).is_err(), "{path}");
    }
    for offset in [Value::Null, json!(0), json!(-1), json!(2), json!("1")] {
        let mut v = setup();
        v["dispatch"]["workCursor"] = offset;
        assert!(step(&v).is_err());
    }
    let mut v = setup();
    v["dispatch"]["cursor"] = json!(1);
    v["dispatch"]["workCursor"] = json!(1);
    assert!(step(&v).is_err());
    let mut v = setup();
    v["release"]["contentReleaseActivation"] = json!({});
    assert!(step(&v).is_err());
}

#[test]
fn even_valid_checksums_cannot_authorize_unselected_or_changed_targets() {
    for (path, value) in [
        ("/requirements/1/required", json!(false)),
        ("/requirements/2/required", json!(false)),
        ("/requirements/1/publicationId", json!("ambiguous:b")),
        ("/requirements/1/target/provider", json!("foreign")),
        ("/requirements/1/target/targetId", json!("other")),
        ("/requirements/1/target/accountId", json!("other")),
        ("/requirements/1/target/connectionId", json!("native:other")),
        ("/requirements/1/placementId", json!("other")),
        ("/operations/1/rowKeys", json!(["one"])),
        ("/operations/0/visibility", json!("private")),
        ("/operations/0/workIds", json!(["a", "a"])),
        (
            "/operations/1/review/publicationIds",
            json!(["copy", "extra"]),
        ),
    ] {
        let mut v = setup();
        *v.pointer_mut(path).unwrap() = value;
        stage(&mut v);
        assert!(step(&v).is_err(), "{path}");
    }
    let mut v = setup();
    v["operations"][0]["extra"] = json!(true);
    stage(&mut v);
    assert!(step(&v).is_err());
}

#[test]
fn site_requires_the_same_review_and_current_host_binding() {
    let mut v = setup();
    v["dispatch"]["cursor"] = json!(1);
    let s = step(&v).unwrap();
    let plan = &v["operations"][1]["review"];
    let current = &v["target"];
    s.verify_site(plan, &[current]).unwrap();
    assert!(s.verify_site(plan, &[]).is_err());
    assert!(s.verify_site(plan, &[current, current]).is_err());
    for field in [
        "websiteId",
        "ownerId",
        "planId",
        "fingerprint",
        "publicationIds",
    ] {
        let mut different = plan.clone();
        different[field] = Value::Null;
        assert!(s.verify_site(&different, &[current]).is_err());
    }
    for key in [
        "tenantId",
        "workspaceId",
        "websiteId",
        "accountId",
        "connectionId",
        "id",
        "serving",
    ] {
        let mut changed = current.clone();
        changed[key] = json!("suspended");
        assert!(s.verify_site(plan, &[&changed]).is_err(), "{key}");
    }
}
