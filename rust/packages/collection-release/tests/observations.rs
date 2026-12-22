use serde_json::{Value, json};
use ubeeq_collection_release::{
    evaluate, instant,
    observations::{Copy, Gallery, Placement, Scope, Unconfirmed},
};

const NOW: &str = "2026-01-15T11:00:00.000Z";
const THEN: &str = "2026-01-15T10:00:00.000Z";
const URL: &str = "https://public.example.test/collections/one";
fn scope() -> Scope<'static> {
    Scope {
        tenant: "t",
        creator: "c",
        collection: "group",
        release: "press",
    }
}
fn requirement(kind: &str, provider: &str, post: &str) -> Value {
    json!({"resultId":kind,"publicationId":"p","workId":"w",
       "target":{"provider":provider,"accountId":"c","connectionId":"account","targetId":"group","postType":post},
       "contentRevision":"4","collectionRevision":"2","placementId":"album","audience":"public","required":true,"kind":kind})
}
fn source() -> Value {
    json!({"workId":"w","tenantId":"t","creatorId":"c","revision":4,"status":"published"})
}
fn publication() -> Value {
    json!({"publicationId":"p","workId":"w","creatorId":"c","tenantId":"t","status":"live","visibility":"public",
        "sync":{"localRevision":4},"publishedAt":THEN,"updatedAt":NOW,
        "providerData":{"contentRepresentation":{"manifest":{"id":"manifest","schemaVersion":1}},"secret":"do-not-serialize"}})
}
fn check(row: &Value, observed: &Value, expected: bool) {
    assert!(!observed.to_string().contains("do-not-serialize"));
    let result = evaluate(
        "press",
        std::slice::from_ref(row),
        std::slice::from_ref(observed),
        &json!({"mode":"all_required"}),
        &[],
        instant(NOW).unwrap(),
    )
    .unwrap();
    assert_eq!(result.ready, expected, "{observed}");
}
#[test]
fn work_only_confirms_the_frozen_copy() {
    let mut r = requirement("native", "site", "work");
    r["representationId"] = json!("manifest");
    let current = Copy::new(scope(), &r, NOW).unwrap();
    let w = source();
    check(&r, &current.native_work(&w, None, None).unwrap(), false);
    let observed = current
        .native_work(&w, Some(&publication()), Some(URL))
        .unwrap();
    check(&r, &observed, true);
    assert_eq!(observed["evidence"]["reference"], "native:p:manifest");
    for (key, value) in [
        ("status", json!("queued")),
        ("visibility", json!("private")),
        ("sync", json!({"localRevision":2})),
        (
            "providerData",
            json!({"contentRepresentation":{"manifest":{"schemaVersion":1,"id":"old"}}}),
        ),
        ("publishedAt", json!("2030-01-01T00:00:00Z")),
    ] {
        let mut p = publication();
        p[key] = value;
        check(
            &r,
            &current.native_work(&w, Some(&p), Some(URL)).unwrap(),
            false,
        );
    }
    let mut changed = w;
    changed["revision"] = json!(5);
    assert_eq!(
        current
            .native_work(&changed, Some(&publication()), None)
            .unwrap()["state"],
        "pending"
    );
}
#[test]
fn changed_placement_remains_visible_even_when_work_is_public() {
    let r = requirement("native", "site", "collection");
    let current = Copy::new(scope(), &r, NOW).unwrap();
    let record = json!({"collectionId":"group","revision":2,"release":"scheduled","scheduledAt":THEN,"destination":"site","audience":"public"});
    let read = |published: &Value, included| {
        current
            .native_collection(
                &source(),
                &publication(),
                Placement {
                    publication: published,
                    included,
                    binding: &r["target"],
                    url: Some(URL),
                },
            )
            .unwrap()
    };
    check(&r, &read(&record, true), true);
    check(&r, &read(&record, false), false);
    for (key, value) in [
        ("revision", json!(3)),
        ("audience", json!("private")),
        ("release", json!("draft")),
        ("scheduledAt", json!("2030-01-01T00:00:00Z")),
    ] {
        let mut changed = record.clone();
        changed[key] = value;
        check(&r, &read(&changed, true), false)
    }
}
#[test]
fn identities_and_scope_are_mandatory() {
    let r = requirement("native", "site", "work");
    let current = Copy::new(scope(), &r, NOW).unwrap();
    assert!(Copy::new(scope(), &r, "2026-01-15T11:00:00").is_err());
    for key in ["tenantId", "creatorId", "workId", "publicationId"] {
        let mut p = publication();
        p[key] = json!("another");
        assert!(current.native_work(&source(), Some(&p), None).is_err());
    }
    for key in [
        "workId",
        "resultId",
        "publicationId",
        "contentRevision",
        "placementId",
        "collectionRevision",
        "audience",
    ] {
        let mut bad = r.clone();
        bad[key] = json!(" id");
        assert!(Copy::new(scope(), &bad, NOW).is_err());
    }
    for state in [
        Unconfirmed::Pending,
        Unconfirmed::Unknown,
        Unconfirmed::Unsupported,
        Unconfirmed::Failed,
    ] {
        check(&r, &current.unconfirmed(state), false);
    }
    for url in [
        "https://public.test/?access_token=do-not-serialize",
        "https://public.test/?next=https%3A%2F%2Finner.test%2F%3Fsig%3Ddo-not-serialize",
    ] {
        assert!(
            current
                .native_work(&source(), Some(&publication()), Some(url))
                .unwrap()["evidence"]
                .get("durableUrl")
                .is_none()
        )
    }
}
fn forum() -> (Value, Value, Value) {
    let expected = requirement("collection_forum", "discord", "forum");
    let destination = json!({"creatorIdentityId":"c","communityDestinationId":"d","channelType":15,"remoteChannelId":"group",
        "remoteGuildId":"c","communityInstallationId":"account","status":"active"});
    let delivery = json!({"communityDestinationId":"d","communityDeliveryId":"sent","status":"sent","updatedAt":THEN,"remoteUrl":URL,
        "discordPublication":{"sourceCollectionId":"group","forum":{"channelId":"group","channelType":15},
        "sourceCollectionRevision":2,"works":[{"workId":"w","revision":4}],
        "batches":[{"status":"sent","messageId":"m1"},{"status":"sent","messageId":"m2"}]}});
    (expected, destination, delivery)
}
#[test]
fn forum_requires_a_unique_delivery_and_every_message() {
    let (r, d, sent) = forum();
    let copy = Copy::new(scope(), &r, NOW).unwrap();
    let read =
        |targets: &Value, deliveries: &[Value]| copy.forum(targets, deliveries, &[], &[]).unwrap();
    let complete = read(&d, std::slice::from_ref(&sent));
    check(&r, &complete, true);
    assert_eq!(complete["evidence"]["remoteIds"], json!(["m1", "m2"]));
    assert_eq!(read(&d, &[sent.clone(), sent.clone()])["state"], "unknown");
    for key in [
        "creatorIdentityId",
        "remoteGuildId",
        "status",
        "remoteChannelId",
    ] {
        let mut other = d.clone();
        other[key] = json!("other");
        assert_eq!(
            read(&other, std::slice::from_ref(&sent))["state"],
            "unsupported"
        );
    }
    let mut changes = vec![sent.clone(); 5];
    changes[0]["remoteLifecycle"] = json!({"state":"removed"});
    changes[1]["discordPublication"]["batches"][1]["status"] = json!("queued");
    changes[2]["discordPublication"]["retainedSourceCollectionRevision"] = json!(1);
    changes[3]["discordPublication"]["retainedSourceWorks"] = json!([]);
    changes[4]["forumReplacement"] = json!({"state":"pending"});
    assert_eq!(read(&d, &changes)["state"], "pending");
    let mut failed = sent;
    failed["status"] = json!("failed");
    assert_eq!(read(&d, &[failed])["state"], "failed");
}
#[test]
fn summaries_need_independent_confirmation_from_the_same_release_and_work() {
    let (r, d, mut sent) = forum();
    sent["discordPublication"]["summaryOnly"] = json!(true);
    let copy = Copy::new(scope(), &r, NOW).unwrap();
    let other = requirement("native", "site", "work");
    let mut confirmed = Copy::new(scope(), &other, NOW)
        .unwrap()
        .native_work(&source(), Some(&publication()), None)
        .unwrap();
    let read = |observed: &[Value]| {
        copy.forum(
            &d,
            std::slice::from_ref(&sent),
            &[r.clone(), other.clone()],
            observed,
        )
        .unwrap()
    };
    check(&r, &read(&[]), false);
    check(&r, &read(std::slice::from_ref(&confirmed)), true);
    check(&r, &read(&[confirmed.clone(), confirmed.clone()]), false);
    confirmed["releaseId"] = json!("other");
    check(&r, &read(&[confirmed]), false);
}
#[test]
fn gallery_distinguishes_unknown_membership_from_legacy_folder_evidence() {
    let mut r = requirement("external_gallery", "deviantart", "gallery");
    r["target"]["targetId"] = json!("album");
    let copy = Copy::new(scope(), &r, NOW).unwrap();
    let account = json!({"externalAccountId":"account","platform":"deviantart","creatorIdentityId":"c","externalUsername":"First",
        "connectionStatus":"connected","externalUserId":"c"});
    let collection = json!({"externalAccountId":"account","externalCollectionExternalId":"album","accessType":"regular",
        "publicUrl":"https://www.deviantart.com/first/gallery/89/Art?token=do-not-serialize"});
    let mapping = json!({"collectionId":"group","remoteGalleryId":"album","accountId":"account","generation":2,"enabled":true});
    let p = publication();
    let read = |remote: &Value, gallery: &Value, assignments: &[Value]| {
        copy.gallery(Gallery {
            account: Some(&account),
            collection: Some(gallery),
            mapping: Some(&mapping),
            publication: Some(&p),
            remote: Some(remote),
            assignments,
        })
        .unwrap()
    };
    let mut remote = json!({"externalAccountId":"account","externalPublicationId":"p","syncStatus":"active",
        "rawMetadataJson":{"gallery_folders":[{"name":"Featured","id":"album"},{"uuid":"album"}]}});
    let result = read(&remote, &collection, &[]);
    check(&r, &result, true);
    assert_eq!(
        result["evidence"]["durableUrl"],
        "https://www.deviantart.com/First/gallery/89"
    );
    remote["rawMetadataJson"]["gallery_folders"][1]["uuid"] = json!("other");
    check(&r, &read(&remote, &collection, &[]), false);
    remote["externalCollectionIds"] = json!(["album"]);
    remote["rawMetadataJson"]["galleryMembershipKnown"] = json!(false);
    check(&r, &read(&remote, &collection, &[]), false);
    remote["rawMetadataJson"]["galleryMembershipKnown"] = json!(true);
    check(&r, &read(&remote, &collection, &[]), true);
    check(
        &r,
        &read(
            &remote,
            &collection,
            &[json!({"externalAccountId":"account","creatorIdentityId":"elsewhere"})],
        ),
        false,
    );
    let mut changed = collection.clone();
    changed["publicUrl"] = json!("https://elsewhere.test/first/gallery/1");
    changed["accessType"] = json!("watchers_only");
    let observed = read(&remote, &changed, &[]);
    check(&r, &observed, false);
    assert_eq!(observed["audience"], "followers");
    assert!(observed["evidence"].get("durableUrl").is_none());
    remote["syncStatus"] = json!("error");
    assert_eq!(read(&remote, &collection, &[])["state"], "failed");
}
#[test]
fn never_echo_destination_configuration() {
    let mut r = requirement("native", "site", "collection");
    r["target"]["credentials"] = json!({"public":"do-not-serialize"});
    let observed = Copy::new(scope(), &r, NOW).unwrap();
    check(&r, &observed.unconfirmed(Unconfirmed::Pending), false);
    let p = json!({"collectionId":"group","revision":2,"release":"published","destination":"site","audience":"public"});
    let result = observed
        .native_collection(
            &source(),
            &publication(),
            Placement {
                publication: &p,
                included: true,
                binding: &r["target"],
                url: Some(URL),
            },
        )
        .unwrap();
    check(&r, &result, true);
    assert_eq!(result["target"].as_object().unwrap().len(), 5);
}
#[test]
fn reject_changed_gallery_target_and_wrong_delivery_scope() {
    let r = requirement("external_gallery", "deviantart", "gallery");
    let observed = Copy::new(scope(), &r, NOW).unwrap();
    assert!(
        observed
            .gallery(Gallery {
                account: None,
                assignments: &[],
                collection: None,
                mapping: None,
                publication: None,
                remote: None
            })
            .is_err()
    );
    let (r, d, mut sent) = forum();
    let observed = Copy::new(scope(), &r, NOW).unwrap();
    sent["tenantId"] = json!("foreign");
    assert!(observed.forum(&d, &[sent], &[], &[]).is_err());
}
