use serde_json::{Value, json};
use ubeeq_creator_collections::{Cover, Error, Scope, Slugs, work_ids};

fn row() -> Value {
    json!({"tenantId":"space","creatorId":"creator","collectionId":"book",
        "status":"draft","slug":"one","slugHistory":["earlier","one"],"extension":{"kept":true}})
}
fn editor() -> Scope<'static> {
    Scope::authorize("space", "creator", true).unwrap()
}

#[test]
fn only_authorized_owners_and_exact_keys() {
    assert!(matches!(
        Scope::authorize("space", "creator", false),
        Err(Error::Denied)
    ));
    assert!(Scope::authorize(" ", "c", true).is_err());
    let entry = row();
    assert_eq!(editor().get("book", Some(&entry)), Ok(&entry));
    assert_eq!(editor().get("other", Some(&entry)), Err(Error::Missing));
    let mut foreign = entry.clone();
    foreign["tenantId"] = json!("other");
    assert_eq!(editor().get("book", Some(&foreign)), Err(Error::Missing));
    assert_eq!(
        editor().create(&foreign, Cover::Unsupported, Slugs::ReservedOnCommit),
        Err(Error::Denied)
    );
    foreign["tenantId"] = json!("space");
    foreign["creatorId"] = json!("other");
    assert_eq!(editor().get("book", Some(&foreign)), Err(Error::Denied));
    assert!(!editor().visible(&foreign, true));
    assert_eq!(
        editor().update(&entry, &foreign, Cover::Unsupported, Slugs::Snapshot(&[])),
        Err(Error::ImmutableOwner)
    );
}
#[test]
fn preserve_only_proven_aliases() {
    let entry = row();
    let mut proposed = entry.clone();
    proposed["slug"] = json!("two");
    proposed["slugHistory"] = json!(["untrusted"]);
    let mut other = row();
    other["collectionId"] = json!("second");
    other["slug"] = json!("untrusted");
    other["slugHistory"] = json!([]);
    let apply = |r: &Value| {
        editor().update(
            &entry,
            &proposed,
            Cover::Unsupported,
            Slugs::Snapshot(std::slice::from_ref(r)),
        )
    };
    let updated = apply(&other).unwrap();
    assert_eq!(updated["slugHistory"], json!(["earlier", "one", "two"]));
    other["slugHistory"] = json!(["two"]);
    assert_eq!(apply(&other), Err(Error::DuplicateSlug));
    other["status"] = json!("deleted");
    assert_eq!(apply(&other).unwrap(), updated);
    assert!(!editor().visible(&other, false));
    assert!(editor().visible(&other, true));
}
#[test]
fn validate_active_private_cover_against_scope() {
    let mut proposed = row();
    proposed["coverAssetId"] = json!("cover");
    let create = |cover| editor().create(&proposed, cover, Slugs::ReservedOnCommit);
    assert_eq!(create(Cover::Unsupported), Err(Error::UnsupportedCover));
    let good = json!({"assetId":"cover","tenantId":"space","creatorId":"creator","status":"ready","storage":{"scope":"private"}});
    assert_eq!(create(Cover::Checked(Some(&good))), Ok(proposed.clone()));
    for (key, value) in [
        ("assetId", json!("x")),
        ("tenantId", json!("other")),
        ("creatorId", json!("other")),
        ("status", json!("deleted")),
        ("storage", json!({"scope":"public"})),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        assert_eq!(
            editor().create(
                &proposed,
                Cover::Checked(Some(&bad)),
                Slugs::ReservedOnCommit
            ),
            Err(Error::InvalidCover)
        );
    }
}
#[test]
fn ordered_memberships_validate_every_work() {
    let ids = work_ids(["\u{feff}b ", " ", "a", "a", "b", "\u{85}"]);
    assert_eq!(ids, ["b", "a", "\u{85}"]);
    let available: Vec<_> = ids
        .iter()
        .rev()
        .map(|id| json!({"tenantId":"space","creatorId":"creator","workId":id,"status":"archived"}))
        .collect();
    let valid = editor().replace(&row(), &ids, &available, "now").unwrap();
    assert_eq!(valid.view["workIds"], json!(ids));
    assert_eq!(
        valid.members[0],
        json!({"workId":"b","collectionId":"book","position":0,"addedAt":"now"})
    );
    let mut invalid = available.clone();
    invalid[0]["creatorId"] = json!("another");
    assert_eq!(
        editor().replace(&row(), &ids, &invalid, "now"),
        Err(Error::InvalidWorks)
    );
    invalid = available.clone();
    invalid.extend(available);
    assert_eq!(
        editor().replace(&row(), &ids, &invalid, "now"),
        Err(Error::InvalidWorks)
    );
    assert!(
        editor()
            .replace(&row(), &[], &[], "now")
            .unwrap()
            .members
            .is_empty()
    );
}
#[test]
fn soft_removal_retains_prior_evidence() {
    let removed = editor().remove(&row(), "now").unwrap();
    assert_eq!(removed["status"], "deleted");
    assert_eq!(removed["deletedAt"], "now");
    assert_eq!(removed["updatedAt"], "now");
    assert_eq!(removed["slugHistory"], row()["slugHistory"]);
    assert_eq!(removed["extension"], row()["extension"]);
    assert_eq!(
        editor().replace(&removed, &[], &[], "now"),
        Err(Error::Missing)
    );
}
