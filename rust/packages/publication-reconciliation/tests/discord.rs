use serde_json::{Value, json};
use ubeeq_publication_reconciliation::{
    Error,
    discord::{Catalogue, Collection, Source},
};

fn job() -> Value {
    json!({"creatorIdentityId":"creator","tenantId":"one","status":"sent",
        "discordPublication":{"works":[{"workId":"story"}],"sourceCollectionId":"draft",
            "batches":[{"files":[{"workId":"story","assetId":"photo","mime":"image/jpeg","checksum":"bytes"}]}]}})
}
fn asset() -> Value {
    json!({"creatorId":"creator","tenantId":"one","assetId":"photo","status":"ready","checksumSha256":"bytes"})
}
fn catalogue<'a>(work: Option<&'a Value>, assets: &'a [Value]) -> Catalogue<'a> {
    Catalogue {
        tenant: "one",
        creator: "creator",
        works: [("story".to_owned(), Source { work, assets })].into(),
    }
}
fn canonical(input: &[u8]) -> String {
    std::str::from_utf8(input).unwrap().to_owned()
}

#[test]
fn only_compare_current_image_bytes_after_delivery() {
    let mut delivery = job();
    let assets = [asset()];
    let work = json!({"creatorId":"creator","tenantId":"one","workId":"story","revision":12});
    assert!(
        !catalogue(Some(&work), &assets)
            .images_changed(&delivery)
            .unwrap()
    );
    assert!(
        catalogue(Some(&work), &[])
            .images_changed(&delivery)
            .unwrap()
    );
    for (field, value) in [
        ("deletedAt", "today"),
        ("replacedByAssetId", "another"),
        ("checksumSha256", "different"),
    ] {
        let mut current = asset();
        current[field] = json!(value);
        assert!(
            catalogue(Some(&work), &[current])
                .images_changed(&delivery)
                .unwrap()
        );
    }
    let empty = Catalogue {
        tenant: "one",
        creator: "creator",
        works: Default::default(),
    };
    assert_eq!(empty.images_changed(&delivery), Err(Error::InvalidSnapshot));
    delivery["status"] = json!("failed");
    assert!(!empty.images_changed(&delivery).unwrap());
    delivery["status"] = json!("sent");
    let files = &mut delivery["discordPublication"]["batches"][0]["files"];
    files[0]["collectionCover"] = json!({"version":1});
    files
        .as_array_mut()
        .unwrap()
        .push(json!({"mime":"video/mp4"}));
    assert!(!empty.images_changed(&delivery).unwrap());
}

#[test]
fn absent_null_and_materialized_work_have_distinct_editor_snapshots() {
    let row = job();
    assert_eq!(
        catalogue(None, &[])
            .source_signature(&row, None, canonical)
            .unwrap(),
        r#"{"value":{"works":[{"assets":[]}]}}"#
    );
    assert_eq!(
        catalogue(Some(&Value::Null), &[])
            .source_signature(&row, None, canonical)
            .unwrap(),
        r#"{"value":{"works":[{"assets":[],"work":null}]}}"#
    );
    let work = json!({"workId":"story","tenantId":"one","creatorId":"creator","title":"Draft"});
    let mut gone = asset();
    gone["assetId"] = json!("tombstone");
    gone["deletedAt"] = json!("yesterday");
    let encoded = catalogue(Some(&work), &[gone, asset()])
        .source_signature(&row, None, canonical)
        .unwrap();
    assert_eq!(
        encoded,
        r#"{"value":{"works":[{"assets":[["bytes","photo","ready"]],"work":{"creatorId":"creator","tenantId":"one","title":"Draft","workId":"story"}}]}}"#
    );
}

#[test]
fn current_collection_replaces_the_saved_work_list_only_when_resolved() {
    let row = job();
    let collection = json!({"creatorId":"creator","tenantId":"one","collectionId":"draft"});
    let mut current = Catalogue {
        tenant: "one",
        creator: "creator",
        works: Default::default(),
    };
    let member = json!({"collectionId":"draft","workId":"other","position":1});
    let members = [member.clone(), member];
    let source = || {
        Some(Collection {
            record: &collection,
            members: &members,
        })
    };
    assert_eq!(
        current.source_signature(&row, source(), canonical),
        Err(Error::InvalidSnapshot)
    );
    current.works.insert(
        "other".into(),
        Source {
            work: None,
            assets: &[],
        },
    );
    let encoded = current.source_signature(&row, source(), canonical).unwrap();
    assert_eq!(
        encoded,
        r#"{"value":{"collection":{"collectionId":"draft","creatorId":"creator","tenantId":"one"},"works":[{"assets":[]},{"assets":[]}]}}"#
    );
    assert!(current.source_signature(&row, None, canonical).is_err());
}

#[test]
fn never_review_crossed_or_ambiguous_references() {
    let row = job();
    let assets = [asset(), asset()];
    assert!(catalogue(None, &assets).images_changed(&row).is_err());
    for (key, value) in [
        ("tenantId", "other"),
        ("creatorId", "unauthorized"),
        ("workId", "moved"),
    ] {
        let mut wrong = asset();
        wrong[key] = json!(value);
        let data = [wrong];
        let view = catalogue(None, &data);
        assert_eq!(view.images_changed(&row), Err(Error::InvalidSnapshot));
        assert_eq!(
            view.source_signature(&row, None, canonical),
            Err(Error::InvalidSnapshot)
        );
    }
    let collection = json!({"tenantId":"one","creatorId":"creator","collectionId":"other"});
    let view = catalogue(None, &[]);
    assert!(
        view.source_signature(
            &row,
            Some(Collection {
                record: &collection,
                members: &[]
            }),
            canonical
        )
        .is_err()
    );
    let mut other = row;
    other["creatorIdentityId"] = "unauthorized".into();
    assert_eq!(
        view.source_signature(&other, None, canonical),
        Err(Error::InvalidSnapshot)
    );
}
