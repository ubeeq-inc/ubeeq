use serde_json::{Value, json};
use ubeeq_collection_release::{
    InvalidInput,
    capture::{Capture, Inventory, Mode, Scope, Website},
    manifest, observations,
};
use ubeeq_runtime_contracts::identity::fingerprint;

fn input() -> Value {
    json!({
        "collection":{"tenantId":"t","creatorId":"c","collectionId":"list","revision":2},
        "works":[{"workId":"a","tenantId":"t","creatorId":"c","revision":4}],
        "organization":{"publications":[{"collectionId":"list","destination":"gallery","release":"published",
        "releasedWorkIds":["a"],"audience":"members","revision":3}]},
        "publications":[{"tenantId":"t","creatorId":"c","workId":"a","publicationId":"p","destination":"feed","status":"live","sync":{"localRevision":2}}]
    })
}
fn capture(v: &Value, mode: Mode) -> Result<Capture, InvalidInput> {
    let list = |name: &str| v[name].as_array().into_iter().flatten().collect::<Vec<_>>();
    let sites = list("sites")
        .into_iter()
        .map(|s| Website {
            destination: "site",
            gallery: &s["gallery"],
            records: observations::Website {
                target: &s["target"],
                attempt: s.get("attempt"),
                intent: s.get("intent"),
                plan: s.get("plan"),
                snapshot: s.get("snapshot").map(|value| ("snapshot", value)),
            },
        })
        .collect::<Vec<_>>();
    Scope {
        tenant: "t",
        creator: "c",
        collection: &v["collection"],
        native_provider: "gallery",
        native_destinations: &["feed".into()],
    }
    .capture(
        mode,
        Inventory {
            works: &list("works"),
            publications: &list("publications"),
            organization: &v["organization"],
            accounts: &list("accounts"),
            remote_publications: &list("remote"),
            forums: &list("forums"),
            websites: &sites,
        },
    )
}

#[test]
fn live_and_requested_revision_have_separate_identities() {
    let mut v = input();
    let frozen = capture(&v, Mode::Current).unwrap().requirements;
    let baseline = capture(&v, Mode::Baseline).unwrap().requirements;
    let d = json!({"provider":"gallery","accountId":"c","connectionId":"native:c","targetId":"list","postType":"collection"});
    assert_eq!(
        frozen[0]["resultId"],
        fingerprint(&json!(["p", d, "4", "3", "list"]))
    );
    assert_eq!(
        baseline[0]["resultId"],
        fingerprint(&json!(["p", d, "2", "3", "list"]))
    );
    v["publications"][0]["status"] = json!("draft");
    assert!(capture(&v, Mode::Baseline).unwrap().requirements.is_empty());
    v["organization"]["publications"][0]["scope"] = json!("selected");
    assert!(capture(&v, Mode::Current).unwrap().requirements.is_empty());
}

#[test]
fn missing_native_copy_only_proposes_a_stable_identity() {
    let mut v = input();
    v["publications"] = json!([]);
    assert_eq!(capture(&v, Mode::Baseline).unwrap(), Capture::default());
    let current = capture(&v, Mode::Current).unwrap();
    let key = format!("native-release-{}", fingerprint(&json!(["t", "a"])));
    assert_eq!(
        current.missing_native,
        [json!({"workId":"a","publicationId":key})]
    );
    assert_eq!(current.requirements[0]["publicationId"], key);
    let mut v = input();
    let mut another = v["publications"][0].clone();
    another["publicationId"] = json!("other");
    v["publications"].as_array_mut().unwrap().push(another);
    assert_eq!(
        capture(&v, Mode::Current).unwrap().requirements[0]["publicationId"],
        "ambiguous:a"
    );
    assert_eq!(capture(&v, Mode::Baseline).unwrap(), Capture::default());
}

#[test]
fn scoped_inventory_never_combines_owners_or_colliding_evidence() {
    for path in [
        "/collection/creatorId",
        "/works/0/tenantId",
        "/publications/0/creatorId",
        "/publications/0/workId",
    ] {
        let mut v = input();
        *v.pointer_mut(path).unwrap() = json!("other");
        assert_eq!(capture(&v, Mode::Current), Err(InvalidInput));
    }
    let mut v = input();
    let p = &mut v["organization"]["publications"];
    p.as_array_mut().unwrap().extend(
        input()["organization"]["publications"]
            .as_array()
            .unwrap()
            .clone(),
    );
    assert_eq!(capture(&v, Mode::Current).unwrap().requirements.len(), 1);
    v["organization"]["publications"][1]["audience"] = json!("public");
    assert_eq!(capture(&v, Mode::Current), Err(InvalidInput));
}

#[test]
fn known_membership_and_selected_publication_control_gallery_capture() {
    let mut v = input();
    v["organization"] = json!({"mappings":[{"id":"m","enabled":true,"accountId":"acct","collectionId":"list","scope":"selected",
        "selections":[{"workId":"a","publicationId":"chosen"}],"remoteGalleryId":"folder","audience":"public","generation":3}]});
    v["accounts"] = json!([{"externalAccountId":"acct","externalUserId":"owner","platform":"art"}]);
    v["remote"] = json!([{"syncStatus":"active","assetId":"a","externalAccountId":"acct","externalPublicationId":"legacy",
        "rawMetadataJson":{"gallery_folders":[{"uuid":"folder"}]}}]);
    let baseline = capture(&v, Mode::Baseline).unwrap();
    assert_eq!(baseline.requirements[0]["publicationId"], "chosen");
    assert_eq!(baseline.requirements[0]["contentRevision"], "unknown");
    v["remote"][0]["rawMetadataJson"]["galleryMembershipKnown"] = json!(false);
    assert_eq!(capture(&v, Mode::Baseline).unwrap(), Capture::default());
    v["organization"]["mappings"][0]["selections"] = json!([]);
    assert_eq!(capture(&v, Mode::Current).unwrap(), Capture::default());
}

#[test]
fn an_optional_forum_never_becomes_required() {
    let mut v = input();
    v["collection"]["discordConnections"] = json!([{"destinationId":"forum"}]);
    v["forums"] = json!([{"provider":"discord","creatorIdentityId":"c","channelType":15,"communityDestinationId":"forum",
        "communityInstallationId":"server","remoteChannelId":"channel"}]);
    let result = capture(&v, Mode::Current).unwrap();
    assert_eq!(result.requirements.len(), 2);
    let forum = result
        .requirements
        .iter()
        .find(|r| r["kind"] == "collection_forum")
        .unwrap();
    assert_eq!(forum["required"], false);
    assert_eq!(forum["target"]["accountId"], "server");
    assert_eq!(forum["target"]["connectionId"], "server");
    assert!(
        result.requirements[0]["resultId"].as_str() < result.requirements[1]["resultId"].as_str()
    );
    manifest::prepare(&json!({"creatorId":"c","tenantId":"t","releaseId":"r","collectionId":"list","generation":1,"requirements":result.requirements})).unwrap();
    v["forums"][0]["creatorIdentityId"] = json!("different");
    assert_eq!(capture(&v, Mode::Current).unwrap().requirements.len(), 1);
}

#[test]
fn website_baseline_uses_the_verified_active_snapshot() {
    let mut v = input();
    v["collection"]["websiteConnections"] = json!([{"destinationId":"site"}]);
    v["organization"]["publications"] = json!([]);
    v["sites"] = json!([{
        "target":{"id":"hosting","accountId":"acct","websiteId":"web","workspaceId":"c","serving":"active","activeAttemptId":"attempt"},
        "gallery":{"id":"g","kind":"works","publicationIds":["old"],"access":"members"},
        "attempt":{"id":"attempt","workspaceId":"c","intentId":"intent","targetId":"hosting","accountId":"acct","state":"published","verification":{"publicConfirmed":true}},
        "intent":{"id":"intent","workspaceId":"c","websiteId":"web","planId":"plan","attemptIds":["attempt"]},
        "plan":{"id":"plan","workspaceId":"c","websiteId":"web","snapshotReference":"snapshot","targets":[{"id":"hosting","accountId":"acct"}]},
        "snapshot":{"website":{"workspaceId":"c","id":"web","namedGalleries":[{"id":"g","access":"public","publicationIds":["old"]}]},
            "galleries":[{"workId":"a","publicationId":"old","revision":2},{"workId":"a","publicationId":"omitted","revision":6}]}
    }]);
    let current = capture(&v, Mode::Current).unwrap().requirements;
    assert_eq!(current[0]["audience"], "members");
    assert_eq!(
        current[0]["publicationId"],
        format!("website-work-{}", fingerprint(&json!(["t", "a", "site"])))
    );
    let baseline = capture(&v, Mode::Baseline).unwrap().requirements;
    assert_eq!(baseline.len(), 1);
    assert_eq!(baseline[0]["publicationId"], "old");
    assert_eq!(baseline[0]["audience"], "public");
    assert_eq!(baseline[0]["contentRevision"], "2");
    v["sites"][0]["attempt"]["verification"]["publicConfirmed"] = json!(false);
    assert!(capture(&v, Mode::Baseline).unwrap().requirements.is_empty());
    v["sites"][0]["plan"]["workspaceId"] = json!("foreign");
    assert_eq!(capture(&v, Mode::Baseline), Err(InvalidInput));
}
