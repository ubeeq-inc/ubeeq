use serde_json::{Value, json};
use ubeeq_creator_collections::{
    Error, Scope,
    destinations::{ApplyMode, GalleryResult, merge},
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

#[test]
fn replace_keeps_inherited_targets_and_marks_omitted_live_copies() {
    let work = work();
    let pubs = [local("prior", "archive")];
    let intents = [intent("mine", "native"), intent("stay", "blog")];
    let review = scope().publishing(&work, &pubs, &intents).unwrap();
    let mut draft = choice("new");
    draft["desiredStatus"] = json!("draft");
    let required = [choice("blog"), choice("new")];
    let plan = review
        .apply(ApplyMode::Replace, &[draft], &required)
        .unwrap();
    assert_eq!(plan.choices().len(), 2);
    let writes = plan.finish(&[], "now", |_| "new-id".into()).unwrap();
    assert_eq!(writes.len(), 4);
    let get = |uid: &str| {
        writes
            .iter()
            .find(|v| v["publicationIntentId"] == uid)
            .unwrap()
    };
    assert_eq!(get("mine")["enabled"], false);
    assert_eq!(get("stay")["enabled"], true);
    assert_eq!(get("new-id")["desiredStatus"], "draft");
    assert_eq!(get("setup:prior")["enabled"], false);
    assert_eq!(get("setup:prior")["publicationId"], "prior");
    let updated = scope()
        .publishing(&work, &pubs, &writes)
        .unwrap()
        .capture(&required)
        .unwrap();
    assert!(updated.is_empty());
}

#[test]
fn empty_replace_is_explicit_and_add_retains_an_existing_schedule() {
    let work = work();
    let mut scheduled = intent("later", "site");
    scheduled["desiredStatus"] = json!("scheduled");
    scheduled["scheduledAt"] = json!("2027-01-01T00:00:00Z");
    let intents = [scheduled];
    let view = scope().publishing(&work, &[], &intents).unwrap();
    assert!(view.stage(&[]).unwrap().is_none());
    let add = view.apply(ApplyMode::Add, &[choice("site")], &[]).unwrap();
    let kept = add.finish(&[], "now", |_| unreachable!()).unwrap();
    assert_eq!(kept[0]["scheduledAt"], intents[0]["scheduledAt"]);
    assert_eq!(kept[0]["desiredStatus"], "scheduled");
    let clear = view.apply(ApplyMode::Replace, &[], &[]).unwrap();
    assert!(clear.choices().is_empty());
    assert_eq!(
        clear.finish(&[], "now", |_| unreachable!()).unwrap()[0]["enabled"],
        false
    );
}

#[test]
fn replace_restricts_gallery_membership_to_reviewed_and_inherited_folders() {
    let work = work();
    let intents = [
        gallery_intent("current", "prior"),
        gallery_intent("second", "required"),
    ];
    let view = scope().publishing(&work, &[], &intents).unwrap();
    let replace = view
        .apply(
            ApplyMode::Replace,
            &[gallery("new")],
            &[gallery("required")],
        )
        .unwrap();
    assert_eq!(replace.gallery_choices()[0].ids, ["new", "required"]);
    assert!(replace.finish(&[], "now", |_| unreachable!()).is_err());
    let mut prepared = intents.to_vec();
    prepared.push(gallery_intent("additional", "new"));
    let results = [GalleryResult {
        account: "acc",
        intents: &prepared,
        preserved: &[],
    }];
    let writes = replace.finish(&results, "now", |_| unreachable!()).unwrap();
    assert_eq!(writes[0]["enabled"], false);
    assert_eq!(writes[0]["galleryExternalCollectionIds"], json!([]));
    assert_eq!(writes[1]["enabled"], true);
    assert_eq!(writes[2]["enabled"], true);
    let add = view
        .apply(ApplyMode::Add, &[gallery("new")], &[gallery("required")])
        .unwrap();
    assert_eq!(add.gallery_choices()[0].ids, ["prior", "required", "new"]);
    assert!(add.gallery_choices()[0].draft);
}

#[test]
fn invalid_or_ambiguous_choices_never_acquire_a_default_status() {
    let work = work();
    let review = scope().publishing(&work, &[], &[]).unwrap();
    for row in [
        json!({"destination":"blog"}),
        json!({"destination":"blog","desiredStatus":"unknown"}),
        json!({"destination":"blog","desiredStatus":"scheduled"}),
        json!({"destination":"blog","desiredStatus":"scheduled","scheduledAt":" "}),
        json!({"destination":"deviantart","desiredStatus":"draft","galleryExternalCollectionIds":["folder"]}),
        json!({"destination":"deviantart","integrationAccountId":"a","desiredStatus":"live","galleryFeature":"false"}),
    ] {
        assert!(
            review
                .apply(ApplyMode::Add, std::slice::from_ref(&row), &[])
                .is_err()
        );
        assert!(review.apply(ApplyMode::Replace, &[], &[row]).is_err());
    }
    let plan = review
        .apply(ApplyMode::Add, &[choice("one"), choice("two")], &[])
        .unwrap();
    assert!(plan.finish(&[], "now", |_| "duplicate".into()).is_err());
}
