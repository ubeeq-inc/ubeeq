use super::*;
fn basic() -> Value {
    json!({"apiVersion":"1","website":{"workspaceId":"w","creatorIdentityId":"c","id":"site","revision":3,"pages":[],"mediaMode":"bundled"},
    "assets":[],"mappings":[],"dependencies":[{"kind":"policy","id":"render","revision":"v1"}],"documents":[],"galleries":[]})
}
fn target() -> Value {
    json!({"id":"one","revision":1,"accountId":"acct","websiteId":"site","workspaceId":"w","family":"remote","config":{"private":"hidden"}})
}
fn create(snapshot: &Value, t: &Value, connection: Option<&Value>) -> Result<Value> {
    let limits = json!({"maxPages":1,"maxAssets":10,"maxBytes":10000});
    let review = Review {
        scope: Scope {
            workspace_id: "w",
            website_id: "site",
            expected_revision: 3,
        },
        actor_id: "actor",
        plan_id: "opaque",
        policy_revision: "policy",
        limits: &limits,
        now: OffsetDateTime::UNIX_EPOCH,
        binding: None,
    };
    review.plan(
        &snapshot["website"],
        snapshot,
        &BTreeMap::new(),
        &[Destination {
            target: t,
            connection,
        }],
    )
}
#[test]
fn private_target_details_never_enter_the_review() {
    let mut t = target();
    let a = create(&basic(), &t, None).unwrap();
    assert!(!a.to_string().contains("hidden"));
    assert_eq!(a["createdAt"], "1970-01-01T00:00:00.000Z");
    assert_eq!(a["expiresAt"], "1970-01-01T00:15:00.000Z");
    assert_eq!(a["snapshotReference"], "publish-snapshot-opaque");
    assert!(a.get("accepted").is_none());
    t["config"] = json!("other");
    assert_eq!(create(&basic(), &t, None).unwrap(), a);
    t["revision"] = json!(2);
    assert_ne!(
        create(&basic(), &t, None).unwrap()["fingerprint"],
        a["fingerprint"]
    );
    t["workspaceId"] = json!("another");
    assert_eq!(create(&basic(), &t, None), Err(FOREIGN));
}
#[test]
fn connection_must_still_belong_to_the_resolved_destination() {
    let mut t = target();
    t["connectionId"] = json!("conn");
    let connection = json!({"id":"conn","revision":4,"workspaceId":"w","accountId":"acct","family":"remote","state":"connected","credentialReference":"private"});
    let approved = create(&basic(), &t, Some(&connection)).unwrap();
    assert_eq!(approved["targets"][0]["connectionRevision"], 4);
    assert!(!approved.to_string().contains("private"));
    for field in ["workspaceId", "id", "accountId", "family", "state"] {
        let mut bad = connection.clone();
        bad[field] = json!("other");
        assert_eq!(
            create(&basic(), &t, Some(&bad)),
            Err(ReviewError("reconnect_required"))
        );
    }
    assert!(create(&basic(), &t, None).is_err());
}
#[test]
fn source_scope_and_exact_revisions_are_mandatory() {
    let mut source = basic();
    for (key, id) in [
        ("documents", "id"),
        ("galleries", "publicationId"),
        ("assets", "id"),
    ] {
        let item = json!({(id):"item","workspaceId":"w","revision":1,"checksum":"check"});
        source[key] = json!([item]);
        let deps = dependencies(&source).unwrap();
        assert_eq!(deps[0]["id"], "site");
        assert_eq!(deps[1]["id"], "render");
        let mut wrong = source.clone();
        wrong[key][0]["workspaceId"] = json!("elsewhere");
        assert_eq!(dependencies(&wrong), Err(FOREIGN));
        wrong[key][0]["workspaceId"] = json!("w");
        wrong[key][0]["revision"] = json!(1.1);
        assert!(dependencies(&wrong).is_err());
    }
    assert_eq!(
        dependencies(&source).unwrap().last().unwrap()["revision"],
        "1:check"
    );
}
#[test]
fn media_sizes_and_public_provenance_are_required_before_approval() {
    let mut source = basic();
    source["assets"] = json!([{"id":"asset","workspaceId":"w","revision":1,"checksum":"digest","approvedPublic":true,"metadataStripped":true}]);
    let caps = json!({"maxPages":1,"maxAssets":1,"maxBytes":500});
    let sizes = BTreeMap::from([("asset".to_owned(), 200)]);
    assert!(limits::check(&source, &caps, &sizes).is_ok());
    assert!(limits::check(&source, &caps, &BTreeMap::new()).is_err());
    assert_eq!(
        limits::check(
            &source,
            &caps,
            &BTreeMap::from([("asset".to_owned(), u64::MAX)])
        ),
        Err(ReviewError("quota_exceeded"))
    );
    for field in ["approvedPublic", "metadataStripped", "bytes"] {
        let mut unsafe_asset = source.clone();
        unsafe_asset["assets"][0][field] = json!(false);
        assert!(limits::check(&unsafe_asset, &caps, &sizes).is_err());
    }
}
