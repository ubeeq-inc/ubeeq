use super::*;

const SCOPE: Scope<'static> = Scope {
    workspace_id: "workspace",
    website_id: "site",
    expected_revision: 4,
};

fn site() -> Value {
    json!({"workspaceId":"workspace","creatorIdentityId":"owner","id":"site","revision":4,
        "title":"Example","locale":"fr-CA","basePath":"/","homePageId":"home",
        "theme":{"id":"neutral","version":"1","settings":{}},"mediaMode":"bundled",
        "galleryDefault":{"destination":{"mode":"local"}},"galleryPublicationIds":[],
        "pages":[{"id":"home","websiteId":"site","workspaceId":"workspace","revision":1,
            "documentId":"doc","title":"Welcome","kind":"home","state":"ready","order":0,"slug":""}],
        "namedGalleries":[{"id":"parent","title":"Parent","slug":"main","kind":"galleries","access":"free","publicationIds":[]}],
        "redirects":[]})
}

fn addition() -> Value {
    json!({"id":"child","title":"Child","slug":"new","kind":"works","parentId":"parent","access":"free","publicationIds":[]})
}

#[test]
fn keeps_all_unrelated_draft_fields_and_never_overwrites() {
    let mut draft = site();
    draft["extension"] = json!({"label":"future field"});
    let result = append_empty_gallery(SCOPE, &draft, &addition(), &[]).unwrap();
    assert!(append_empty_gallery(SCOPE, &result, &addition(), &[]).is_err());
    assert!(
        append_empty_gallery(
            Scope {
                expected_revision: 5,
                ..SCOPE
            },
            &result,
            &addition(),
            &[]
        )
        .is_err()
    );
    draft["revision"] = json!(5);
    draft["namedGalleries"]
        .as_array_mut()
        .unwrap()
        .push(addition());
    assert_eq!(result, draft);
}

#[test]
fn blocks_unrelated_history_and_cross_workspace_edits() {
    for key in ["workspaceId", "id"] {
        let mut other = site();
        other[key] = json!("other");
        assert_eq!(
            append_empty_gallery(SCOPE, &other, &addition(), &[]),
            Err(Error::Scope)
        );
        assert_eq!(
            append_empty_gallery(SCOPE, &site(), &addition(), &[other]),
            Err(Error::Scope)
        );
    }
    let mut deleted = site();
    deleted["deletedAt"] = Value::Null;
    assert_eq!(
        append_empty_gallery(SCOPE, &deleted, &addition(), &[]),
        Err(Error::Scope)
    );
}

#[test]
fn rejects_other_effects_and_nested_containers() {
    for (key, value) in [
        ("publicationIds", json!(["existing"])),
        ("kind", json!("galleries")),
        ("access", json!("preview")),
        ("hostingTargetId", json!("target")),
        ("purchaseLinks", json!([])),
        ("parentId", json!("child")),
        ("parentId", json!("missing")),
    ] {
        let mut candidate = addition();
        candidate[key] = value;
        assert!(
            append_empty_gallery(SCOPE, &site(), &candidate, &[]).is_err(),
            "{key}"
        );
    }
}

#[test]
fn newest_alias_wins_and_restored_route_supersedes_redirect() {
    let mut previous = site();
    previous["namedGalleries"][0]["slug"] = json!("earlier");
    previous["redirects"] =
        json!([{"from":"/alias/","to":"/galleries/collections/earlier/","status":301}]);
    let mut older = site();
    older["redirects"] = json!([{"from":"/alias/","to":"/","status":301}]);
    let mut draft = site();
    draft["redirects"] = json!([{"from":"/galleries/collections/main/new/","to":"/","status":308}]);
    let result = append_empty_gallery(SCOPE, &draft, &addition(), &[previous, older]).unwrap();
    assert_eq!(
        result["redirects"],
        json!([
            {"from":"/galleries/collections/earlier/","to":"/galleries/collections/main/","status":301},
            {"from":"/alias/","to":"/galleries/collections/main/","status":301}
        ])
    );
}

#[test]
fn unicode_and_route_aliases_have_one_normalized_key() {
    assert_eq!(
        routes::path("//CAFE\u{301}/日/"),
        Ok("/caf%C3%A9/%E6%97%A5/".into())
    );
    for invalid in [
        "a/../b", "%2e", "x?query", "x#key", "com1", "LPT1", "a\\b", "a b", "_file",
    ] {
        assert_eq!(routes::path(invalid), Err(Error::InvalidPath));
    }
    let mut draft = site();
    let mut other = addition();
    other["slug"] = json!("NEW");
    other["id"] = json!("other");
    draft["namedGalleries"].as_array_mut().unwrap().push(other);
    assert_eq!(
        append_empty_gallery(SCOPE, &draft, &addition(), &[]),
        Err(Error::Collision)
    );
}

#[test]
fn checks_document_bindings_and_links_again_before_saving() {
    let mut draft = site();
    draft["pages"][0]["workspaceId"] = json!("outside");
    assert!(append_empty_gallery(SCOPE, &draft, &addition(), &[]).is_err());
    for url in [
        "https://user@example.invalid/",
        "https://example.invalid/?%74oken=x",
        "https://example.invalid/#api_key=placeholder",
        "/unknown/",
    ] {
        let mut draft = site();
        draft["redirects"] = json!([{"from":"/alias","to":url,"status":301}]);
        assert!(append_empty_gallery(SCOPE, &draft, &addition(), &[]).is_err());
    }
}
