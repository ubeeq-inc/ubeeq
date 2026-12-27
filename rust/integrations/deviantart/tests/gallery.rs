use serde_json::{Value, json};
use ubeeq_deviantart::gallery::*;

const SCOPE: Scope<'static> = Scope {
    tenant: "tenant",
    creator: "creator",
    work: "work",
    account: "account",
};
const ADD: Mode = Mode::Add {
    preserve_in_progress: false,
};
const KEEP: Mode = Mode::Add {
    preserve_in_progress: true,
};

fn fixture() -> Vec<Value> {
    [("red","regular"),("blue","regular"),("green","regular"),("pay","premium"),("sale","premium"),("fans","watchers_only"),("unknown","restricted")]
    .into_iter().map(|(id,access)|json!({"externalAccountId":"account","externalCollectionExternalId":id,"name":id,"accessType":access,"syncStatus":"active"})).collect()
}
fn remote(id: &str, ids: &[&str]) -> Value {
    json!({"externalPublicationId":id,"externalAccountId":"account","assetId":"work","platform":"deviantart",
        "syncStatus":"active","externalContentId":format!("post-{id}"),"externalCollectionIds":ids})
}
fn local(id: &str) -> Value {
    json!({"publicationId":id,"tenantId":"tenant","creatorId":"creator","workId":"work",
        "destination":"deviantart","integrationAccountId":"account","status":"live"})
}
fn intent(id: &str, ids: &[&str]) -> Value {
    let mut value = local(id);
    value["publicationIntentId"] = json!(format!("intent-{id}"));
    value["enabled"] = json!(true);
    value["desiredStatus"] = json!("draft");
    value["galleryExternalCollectionIds"] = json!(ids);
    value
}
fn selection(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn detects_restrictions_from_the_provider_record() {
    for (kind, wanted) in [
        ("Paid", "premium"),
        ("watcher", "watchers_only"),
        ("unknown", "restricted"),
    ] {
        let expected = match wanted {
            "premium" => Access::Premium,
            "watchers_only" => Access::WatchersOnly,
            _ => Access::Unverified,
        };
        assert_eq!(
            Access::observed(
                &json!({"premium_folder_data":{"type":kind}}),
                Access::Regular
            ),
            expected
        );
    }
    assert_eq!(
        Access::observed(&json!({"name":"Regular"}), Access::Premium),
        Access::Premium
    );
}

#[test]
fn legacy_membership_is_recovered_only_without_a_new_observation() {
    let mut saved = remote("A", &[]);
    saved["rawMetadataJson"] = json!({"gallery_folder_id":" red ","gallery_folders":[{"folderid":"red"},{"uuid":"blue"},{"name":"FEATURED","id":"hidden"}],"galleries":[{"id":"green"}]});
    let expected = Membership {
        ids: selection(&["red", "blue", "green"]),
        known: true,
        featured: Some(true),
    };
    assert_eq!(Membership::stored(&saved).unwrap(), expected);
    saved["syncStatus"] = json!("draft");
    assert_eq!(Membership::stored(&saved).unwrap(), Membership::default());
    saved["syncStatus"] = json!("active");
    saved["rawMetadataJson"]["galleryMembershipKnown"] = json!(false);
    assert_eq!(Membership::stored(&saved).unwrap(), Membership::default());
    assert_eq!(
        Membership::observed(&json!({"galleries":[]})),
        Membership {
            known: true,
            featured: Some(false),
            ids: vec![]
        }
    );
}

#[test]
fn ordered_groups_keep_exclusive_audiences_separate() {
    let galleries = fixture();
    let inv = Inventory::load(
        SCOPE,
        Records {
            galleries: &galleries,
            ..Records::default()
        },
    )
    .unwrap();
    let plan = inv
        .plan(
            &selection(&["fans", "blue", "pay", "red", "blue"]),
            Desired::Draft,
            ADD,
        )
        .unwrap();
    assert_eq!(
        plan.iter().map(|p| p.galleries.clone()).collect::<Vec<_>>(),
        [
            selection(&["blue", "red"]),
            selection(&["fans"]),
            selection(&["pay"])
        ]
    );
    assert!(plan.iter().all(|p| p.target == Target::Prepare));
    for ids in [
        vec![],
        selection(&["unknown"]),
        selection(&["pay", "absent"]),
    ] {
        assert_eq!(
            inv.plan(&ids, Desired::Live, KEEP),
            Err(Error::UnverifiedGallery)
        );
    }
}

#[test]
fn observed_and_pending_regular_destinations_are_preserved() {
    let galleries = fixture();
    let publications = [local("A")];
    let remote = [remote("A", &["red"])];
    let intents = [intent("A", &["blue", "pay", "red"])];
    let inv = Inventory::load(
        SCOPE,
        Records {
            galleries: &galleries,
            remote: &remote,
            publications: &publications,
            intents: &intents,
            jobs: &[],
        },
    )
    .unwrap();
    assert_eq!(
        inv.plan(&selection(&["green"]), Desired::Draft, ADD)
            .unwrap(),
        vec![Placement {
            galleries: selection(&["red", "blue", "green"]),
            target: Target::Reuse("A".into())
        }]
    );
}

#[test]
fn replacement_can_move_exactly_one_exclusive_publication() {
    let galleries = fixture();
    let publications = [local("A"), local("B")];
    let remote = [remote("A", &["pay"]), remote("B", &["fans"])];
    let one = Records {
        galleries: &galleries,
        remote: &remote[..1],
        publications: &publications,
        ..Records::default()
    };
    let inv = Inventory::load(SCOPE, one).unwrap();
    let ids = selection(&["sale"]);
    assert_eq!(
        inv.plan(&ids, Desired::Live, ADD).unwrap()[0].target,
        Target::Prepare
    );
    assert_eq!(
        inv.plan(&ids, Desired::Live, Mode::Replace).unwrap()[0].target,
        Target::Reuse("A".into())
    );
    let both = Inventory::load(
        SCOPE,
        Records {
            remote: &remote,
            ..one
        },
    )
    .unwrap();
    assert_eq!(
        both.plan(&ids, Desired::Live, Mode::Replace),
        Err(Error::AmbiguousMove)
    );
}

#[test]
fn a_busy_copy_only_allows_exact_preservation() {
    let galleries = fixture();
    let publications = [local("A")];
    let remote = [remote("A", &["red"])];
    let intents = [intent("A", &["red"])];
    for state in ["queued", "processing", "retry_scheduled", "rate_limited"] {
        let jobs = [
            json!({"externalAccountId":"account","payload":{"externalPublicationId":"A"},"status":state}),
        ];
        let inventory = Inventory::load(
            SCOPE,
            Records {
                galleries: &galleries,
                remote: &remote,
                publications: &publications,
                intents: &intents,
                jobs: &jobs,
            },
        )
        .unwrap();
        let red = selection(&["red"]);
        assert_eq!(
            inventory.plan(&red, Desired::Draft, KEEP).unwrap()[0].target,
            Target::KeepInProgress("A".into())
        );
        for (ids, status, mode) in [
            (&red, Desired::Live, KEEP),
            (&red, Desired::Draft, ADD),
            (&selection(&["blue"]), Desired::Draft, KEEP),
        ] {
            assert!(matches!(
                inventory.plan(ids, status, mode),
                Err(Error::InProgress { .. })
            ));
        }
        let edit = Edit {
            add: &[],
            remove: &red,
            desired: Desired::Live,
            additional: false,
        };
        assert_eq!(
            inventory.edit_intents(&edit, "now"),
            Err(Error::EditConflict)
        );
    }
}

#[test]
fn a_single_account_intent_stays_attached_to_its_original_publication() {
    let galleries = fixture();
    let mut old = intent("A", &["red"]);
    old.as_object_mut().unwrap().remove("publicationId");
    old["metadataPolicy"] = json!("custom");
    old["metadataOverrides"] = json!({"title":"chosen"});
    let publications = [local("A")];
    let intents = [old];
    let inv = Inventory::load(
        SCOPE,
        Records {
            galleries: &galleries,
            publications: &publications,
            intents: &intents,
            ..Records::default()
        },
    )
    .unwrap();
    let row = inv
        .placement_intent("A", &selection(&["blue"]), Desired::Draft, "now")
        .unwrap();
    assert_eq!(row["metadataOverrides"]["title"], "chosen");
    assert_eq!(row["publicationIntentId"], "intent-A");
    let work = work();
    let account = account();
    let next = inv
        .draft(DraftRequest {
            gallery: "fans",
            ..request(&work, &account)
        })
        .unwrap();
    assert_eq!(next.intents.len(), 2);
    assert_eq!(next.intents[0]["publicationId"], "A");
    assert_eq!(next.intents[1]["metadataPolicy"], "follow_standard");
    assert!(next.intents[1].get("metadataOverrides").is_none());
}

#[test]
fn removing_a_restricted_gallery_never_makes_the_copy_public() {
    let galleries = fixture();
    let publications = [local("A")];
    let remote = [remote("A", &["fans"])];
    let inv = Inventory::load(
        SCOPE,
        Records {
            galleries: &galleries,
            publications: &publications,
            remote: &remote,
            ..Records::default()
        },
    )
    .unwrap();
    let remove = selection(&["fans"]);
    let edit = Edit {
        add: &[],
        remove: &remove,
        additional: false,
        desired: Desired::Draft,
    };
    let row = inv.edit_intents(&edit, "now").unwrap().remove(0);
    assert_eq!(row["enabled"], false);
    assert_eq!(row["galleryFeature"], false);
    assert_eq!(row["galleryExternalCollectionIds"], json!([]));
    let add = Edit {
        remove: &[],
        add: &selection(&["red"]),
        ..edit
    };
    assert_eq!(
        inv.edit_intents(&add, "now"),
        Err(Error::SeparateCopiesRequired)
    );
}

fn account() -> Value {
    json!({"externalAccountId":"account","externalUserId":"subject","userId":"owner","platform":"deviantart",
    "deviantArtPublishingPreset":{"defaultTags":["image"],"addWatermark":true,"isMature":true,"matureLevel":"moderate","noAi":true}})
}
fn work() -> Value {
    json!({"tenantId":"tenant","creatorId":"creator","workId":"work","title":"Original","description":"body","status":"draft","kind":"image","revision":5})
}
fn request<'a>(work: &'a Value, account: &'a Value) -> DraftRequest<'a> {
    DraftRequest {
        work,
        account,
        gallery: "red",
        target: Desired::Draft,
        preview: false,
        now: "now",
    }
}

#[test]
fn drafts_are_private_stable_and_recover_partial_records() {
    let galleries = fixture();
    let source = Records {
        galleries: &galleries,
        ..Records::default()
    };
    let account = account();
    let work = work();
    let inv = Inventory::load(SCOPE, source).unwrap();
    let draft = inv.draft(request(&work, &account)).unwrap();
    assert!(draft.created);
    assert_eq!(
        draft.publication_id,
        "da-gallery-c42df7ed5d2f41a0eb559fac2fb6490a3a6dfc59ef85032dad9d8adf1f27a457"
    );
    let remote = [draft.remote.unwrap()];
    let publications = [draft.publication.unwrap()];
    assert_eq!(publications[0]["visibility"], "private");
    assert_eq!(publications[0]["providerData"]["noai"], true);
    assert_eq!(publications[0]["providerData"]["targetStatus"], "draft");
    assert_eq!(draft.intents[0]["desiredStatus"], "draft");
    let partial = Inventory::load(
        SCOPE,
        Records {
            remote: &remote,
            ..source
        },
    )
    .unwrap()
    .draft(request(&work, &account))
    .unwrap();
    assert!(partial.remote.is_none());
    assert_eq!(partial.publication.as_ref(), Some(&publications[0]));
    let complete = Inventory::load(
        SCOPE,
        Records {
            remote: &remote,
            publications: &publications,
            intents: &draft.intents,
            ..source
        },
    )
    .unwrap()
    .draft(request(&work, &account))
    .unwrap();
    assert_eq!(draft.publication_id, complete.publication_id);
    assert!(
        !complete.created
            && complete.remote.is_none()
            && complete.publication.is_none()
            && complete.intents.is_empty()
    );
    assert_eq!(
        inv.draft(DraftRequest {
            preview: true,
            gallery: "pay",
            ..request(&work, &account)
        }),
        Err(Error::PreviewRequiresRegular)
    );
}

#[test]
fn cross_account_and_creator_records_cannot_join_the_review() {
    let mut gallery = fixture();
    gallery[0]["externalAccountId"] = json!("other");
    let mut other = local("A");
    other["creatorId"] = json!("else");
    for evidence in [
        Records {
            galleries: &gallery,
            ..Records::default()
        },
        Records {
            publications: &[other],
            ..Records::default()
        },
        Records {
            jobs: &[json!({"externalAccountId":"other","status":"processing"})],
            ..Records::default()
        },
    ] {
        assert!(matches!(
            Inventory::load(SCOPE, evidence),
            Err(Error::WrongScope)
        ));
    }
    let galleries = fixture();
    let inv = Inventory::load(
        SCOPE,
        Records {
            galleries: &galleries,
            ..Records::default()
        },
    )
    .unwrap();
    for k in ["tenantId", "creatorId", "workId"] {
        let mut foreign = work();
        foreign[k] = json!("different");
        assert_eq!(
            inv.draft(request(&foreign, &account())),
            Err(Error::WrongScope)
        );
    }
}
