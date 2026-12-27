use serde_json::{Value, json};
use ubeeq_creator_collections::{
    Error, Scope,
    destinations::{GalleryResult, merge},
};

fn scope() -> Scope<'static> {
    Scope::authorize("tenant", "creator", true).unwrap()
}
fn work() -> Value {
    json!({"tenantId":"tenant","creatorId":"creator","workId":"work"})
}
fn collection() -> Value {
    json!({"tenantId":"tenant","creatorId":"creator","collectionId":"one","status":"draft","title":"Images","websiteConnections":[{"destinationId":"site"}]})
}
fn member() -> Value {
    json!({"collectionId":"one","workId":"work"})
}
fn org() -> Value {
    json!({"mappings":[
    {"authority":"native","enabled":true,"collectionId":"one","accountId":"acc","remoteGalleryId":"two"},
    {"authority":"remote","enabled":true,"collectionId":"one","accountId":"acc","remoteGalleryId":"other"}],
    "publications":[{"collectionId":"one","release":"released"},{"collectionId":"one","release":"unpublished"}]})
}
fn choice(destination: &str) -> Value {
    json!({"destination":destination,"desiredStatus":"live"})
}
fn gallery(id: &str) -> Value {
    json!({"destination":"deviantart","integrationAccountId":"acc","desiredStatus":"live","galleryExternalCollectionIds":[id]})
}
fn local(id: &str, destination: &str) -> Value {
    let mut item = work();
    item["publicationId"] = json!(id);
    item["destination"] = json!(destination);
    item["status"] = json!("live");
    item
}
fn intent(id: &str, destination: &str) -> Value {
    let mut item = work();
    item["publicationIntentId"] = json!(id);
    item["destination"] = json!(destination);
    item["desiredStatus"] = json!("draft");
    item["enabled"] = json!(true);
    item
}
fn gallery_intent(id: &str, folder: &str) -> Value {
    let mut row = intent(id, "deviantart");
    row["integrationAccountId"] = json!("acc");
    row["publicationId"] = json!(format!("pub-{id}"));
    row["galleryExternalCollectionIds"] = json!([folder]);
    row
}

#[test]
fn direct_membership_combines_current_native_mappings_and_sites() {
    let state = org();
    let mut c = collection();
    let m = member();
    let rows = scope()
        .required_destinations(&work(), &state, "native", [(&c, &m)])
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["galleryExternalCollectionIds"], json!(["two"]));
    assert_eq!(rows[1]["destination"], "native");
    assert_eq!(rows[2]["integrationAccountId"], "site");
    for r in rows {
        assert_eq!(r["collectionTitle"], "Images");
    }
    c["managementState"] = json!("archived");
    assert!(
        scope()
            .required_destinations(&work(), &state, "native", [(&c, &m)])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn deny_foreign_and_contradictory_memberships() {
    let mut foreign = collection();
    foreign["creatorId"] = json!("different");
    let bad = json!({"collectionId":"one","workId":"different"});
    assert_eq!(
        scope().required_destinations(&work(), &org(), "native", [(&foreign, &member())]),
        Err(Error::Denied)
    );
    assert_eq!(
        scope().required_destinations(&work(), &org(), "native", [(&collection(), &bad)]),
        Err(Error::InvalidWorks)
    );
    let mut state = org();
    state["tenantId"] = json!("other");
    assert_eq!(
        scope().required_destinations(&work(), &state, "native", [(&collection(), &member())]),
        Err(Error::Denied)
    );
}

#[test]
fn preserve_independent_status_and_remove_only_inherited_gallery_ids() {
    let mut first = gallery_intent("a", "one");
    first["galleryFeature"] = json!(true);
    let second = gallery_intent("b", "two");
    let work = work();
    let intents = [first, second, intent("local", "native")];
    let review = scope().publishing(&work, &[], &intents).unwrap();
    let captured = review.capture(&[]).unwrap();
    assert_eq!(
        captured[0]["galleryExternalCollectionIds"],
        json!(["one", "two"])
    );
    assert!(captured[0].get("galleryFeature").is_none());
    let independent = review.capture(&[gallery("two"), choice("native")]).unwrap();
    assert_eq!(independent.len(), 1);
    assert_eq!(
        independent[0]["galleryExternalCollectionIds"],
        json!(["one"])
    );
    let mut third = gallery("three");
    third["galleryFeature"] = json!(true);
    let merged = merge(captured.iter().chain([&third, &gallery("two")])).unwrap();
    assert_eq!(
        merged[0]["galleryExternalCollectionIds"],
        json!(["one", "two", "three"])
    );
    assert_eq!(merged[0]["galleryFeature"], true);
    assert_eq!(merged[0]["desiredStatus"], "draft");
    assert!(
        review
            .stage(&[gallery("one"), gallery("two"), choice("native")])
            .unwrap()
            .is_none()
    );
}

#[test]
fn do_not_reselect_a_disabled_live_post() {
    let work = work();
    let mut old = intent("saved", "native");
    old["enabled"] = json!(false);
    let intents = [old];
    let pubs = [local("local", "native"), local("other", "blog")];
    let review = scope().publishing(&work, &pubs, &intents).unwrap();
    assert_eq!(review.capture(&[]).unwrap(), [choice("blog")]);
    let plan = review.stage(&[choice("blog")]).unwrap();
    assert!(plan.is_none());
    let plan = review.stage(&[choice("gallery")]).unwrap().unwrap();
    let saved = plan
        .finish(&[], "now", |r| r["destination"].as_str().unwrap().into())
        .unwrap();
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[0]["enabled"], false);
    assert_eq!(saved[1]["destination"], "blog");
}

#[test]
fn keep_schedules_and_explicitly_tombstone_unselected_copies() {
    let work = work();
    let mut prior = intent("scheduled", "native");
    prior["desiredStatus"] = json!("scheduled");
    prior["scheduledAt"] = json!("later");
    let mut pubs = [local("draft", "blog")];
    pubs[0]["status"] = json!("publishing");
    let intents = [prior];
    let review = scope().publishing(&work, &pubs, &intents).unwrap();
    let plan = review
        .stage(&[choice("native"), choice("local")])
        .unwrap()
        .unwrap();
    let writes = plan.finish(&[], "now", |_| "new".into()).unwrap();
    assert_eq!(writes[0]["scheduledAt"], "later");
    assert_eq!(writes[0]["desiredStatus"], "scheduled");
    assert_eq!(writes[2]["publicationIntentId"], "setup:draft");
    assert_eq!(writes[2]["enabled"], false);
    assert_eq!(
        plan.finish(&[], "now", |_| "scheduled".into()),
        Err(Error::InvalidRecord)
    );
}

#[test]
fn preserve_a_busy_sibling_and_require_complete_account_evidence() {
    let work = work();
    let intents = [gallery_intent("a", "one")];
    let review = scope().publishing(&work, &[], &intents).unwrap();
    let plan = review.stage(&[gallery("two")]).unwrap().unwrap();
    let chosen = &plan.gallery_choices()[0];
    assert_eq!(chosen.ids, ["one", "two"]);
    assert!(chosen.draft);
    assert_eq!(
        plan.finish(&[], "now", |_| unreachable!()),
        Err(Error::InvalidRecord)
    );
    let mut staged = vec![intents[0].clone(), gallery_intent("b", "two")];
    let keep = vec!["pub-a".to_owned()];
    let finish = |rows: &[Value]| {
        plan.finish(
            &[GalleryResult {
                account: "acc",
                intents: rows,
                preserved: &keep,
            }],
            "now",
            |_| unreachable!(),
        )
    };
    let changes = finish(&staged).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["publicationId"], "pub-b");
    assert_eq!(changes[0]["desiredStatus"], "draft");
    assert_eq!(finish(&staged[..1]), Err(Error::InvalidRecord));
    staged[1]["creatorId"] = json!("different");
    assert_eq!(finish(&staged), Err(Error::Denied));
    staged[0]["updatedAt"] = json!("changed");
    assert_eq!(finish(&staged), Err(Error::InvalidRecord));
}

#[test]
fn reject_scope_confusion_and_duplicate_rows_before_planning() {
    let p = local("copy", "blog");
    let mut prior = intent("intent", "native");
    prior["publicationId"] = json!("copy");
    assert!(matches!(
        scope().publishing(&work(), &[p], &[prior]),
        Err(Error::Denied)
    ));
    let item = gallery_intent("intent", "one");
    assert!(matches!(
        scope().publishing(&work(), &[], &[item.clone(), item]),
        Err(Error::InvalidRecord)
    ));
    let mut foreign = intent("x", "blog");
    foreign["tenantId"] = json!("foreign");
    assert!(matches!(
        scope().publishing(&work(), &[], &[foreign]),
        Err(Error::Denied)
    ));
}

#[test]
fn removal_is_specific_to_the_reviewed_copy() {
    let work = work();
    let mut other = gallery("two");
    other["collectionTitle"] = json!("Two");
    let mut first = gallery("one");
    first["collectionTitle"] = json!("One");
    let intents = [gallery_intent("a", "one"), gallery_intent("b", "two")];
    let review = scope().publishing(&work, &[], &intents).unwrap();
    let required = [other, first.clone(), first];
    let mut change = json!({"destination":"deviantart","integrationAccountId":"acc","publicationId":"pub-a","enabled":false});
    assert_eq!(
        review.removal_conflicts(&required, &change, &[]).unwrap(),
        ["One"]
    );
    change.as_object_mut().unwrap().remove("publicationId");
    assert_eq!(
        review.removal_conflicts(&required, &change, &[]).unwrap(),
        ["Two", "One"]
    );
    change["enabled"] = json!(true);
    change["galleryRemoveIds"] = json!(["two"]);
    assert_eq!(
        review.removal_conflicts(&required, &change, &[]).unwrap(),
        ["Two"]
    );
}
