use serde_json::{Value, json};
use ubeeq_website_routes::*;

fn site() -> Value {
    json!({"workspaceId":"w","creatorIdentityId":"c","id":"site","title":"Studio <&>",
        "locale":"en","basePath":"","revision":1,"homePageId":"start","mediaMode":"linked",
        "theme":{"id":"neutral","version":"1","settings":{}},
        "pages":[{"id":"start","kind":"home","state":"ready","title":"Index","revision":1,"order":0,
        "websiteId":"site","workspaceId":"w","documentId":"doc"}],
        "galleryPublicationIds":["p"],"galleryDefault":{"destination":{"mode":"local"}},"redirects":[]})
}
#[test]
fn directory_segments_are_normalized_and_encoded_once() {
    assert_eq!(
        website_path("A//E\u{301}cole/017").unwrap(),
        "/a/%C3%A9cole/017/"
    );
    for raw in [
        "//../",
        "%2e",
        "%252f",
        "com1",
        "a\\b",
        "a b",
        "a#b",
        "/x/aux/",
        "a\u{0345}\u{0300}",
    ] {
        assert_eq!(website_path(raw).unwrap_err().code, "invalid_path");
    }
}
#[test]
fn never_echo_private_parameters_in_link_diagnostics() {
    for address in [
        "https://example.test/#access_token=omit-me",
        "https://example.test/?%53ig=omit-me",
        "https://example.test/?X-Amz-Date=omit-me",
        "https://user:omit-me@example.test/",
        "https://example.test/?api-key=omit-me",
    ] {
        let err = website_external_url(address, false).unwrap_err();
        assert_eq!(err.code, "invalid_url");
        assert!(!err.message.contains("omit-me"))
    }
    assert!(website_external_url("mailto:contact@example.test", false).is_err());
    assert!(website_external_url("mailto:contact@example.test", true).is_ok());
}

#[test]
fn menu_and_editorial_parentage_are_distinct() {
    let mut s = site();
    for (id, parent) in [("a", None), ("b", Some("a")), ("c", None)] {
        s["pages"].as_array_mut().unwrap().push(json!({"id":id,"kind":"page","slug":id,"parentId":parent,
         "state":"ready","title":"Page","revision":1,"order":1,"websiteId":"site","workspaceId":"w","documentId":id,"navigation":true}));
    }
    s["pages"][3]["navigationParentId"] = json!("b");
    assert_eq!(website_routes(&s).unwrap_err().code, "invalid_navigation");
    s["pages"][2]["navigationParentId"] = Value::Null;
    let routes = website_routes(&s).unwrap();
    assert_eq!(routes["b"], "/a/b/");
    assert_eq!(routes["c"], "/c/");
    assert_eq!(
        routes.keys().map(String::as_str).collect::<Vec<_>>(),
        ["start", "a", "b", "c"]
    );
}

#[test]
fn redirects_only_target_known_ready_routes() {
    let mut s = site();
    s["redirects"] = json!([{"from":"before","to":"/","status":301},{"from":"before-two","to":"/before","status":308}]);
    assert_eq!(website_routes(&s).unwrap_err().code, "invalid_redirect");
    s["redirects"][1] = json!({"from":"BEFORE","to":"https://example.test/","status":308});
    assert_eq!(website_routes(&s).unwrap_err().code, "route_collision");
}
#[test]
fn signed_destination_never_becomes_a_local_fallback() {
    let s = site();
    let card = json!({"workspaceId":"w","publicationId":"p","publicAssetIds":["asset"],"slug":"ink",
        "destination":{"destination":{"mode":"connected","destinationId":"d","accountId":"a"},
        "missing":"fallback","fallback":{"mode":"local"}}});
    let mapping = json!({"workspaceId":"w","publicationId":"p","destinationId":"d","accountId":"a","publicUrl":"https://example.test/?sig=private"});
    assert_eq!(
        resolve_website_gallery(&s, &card, &[mapping])
            .unwrap_err()
            .code,
        "invalid_url"
    );
    assert_eq!(
        resolve_website_gallery(&s, &card, &[]).unwrap()["href"],
        "/galleries/ink/"
    );
}
#[test]
fn connected_targets_require_one_exact_authorized_mapping() {
    let s = site();
    let card = json!({"workspaceId":"w","publicationId":"p","destination":{"destination":{
        "mode":"connected","destinationId":"d","accountId":"a","spaceId":"room"}}});
    let mapping = json!({"workspaceId":"w","publicationId":"p","destinationId":"d","accountId":"a","spaceId":"room","publicUrl":"https://example.test/item"});
    for key in [
        "workspaceId",
        "publicationId",
        "destinationId",
        "accountId",
        "spaceId",
    ] {
        let mut other = mapping.clone();
        other[key] = json!("elsewhere");
        assert_eq!(
            resolve_website_gallery(&s, &card, &[other])
                .unwrap_err()
                .code,
            "missing_destination"
        );
    }
    assert_eq!(
        resolve_website_gallery(&s, &card, &[mapping.clone(), mapping])
            .unwrap_err()
            .code,
        "ambiguous_destination"
    );
}
#[test]
fn a_protected_gallery_cannot_request_a_local_copy() {
    let card = json!({"workspaceId":"w","publicationId":"p","premium":true,"generateLocal":true,"publicAssetIds":["asset"],
       "destination":{"destination":{"mode":"manual","url":"https://example.test/gallery"}}});
    assert_eq!(
        resolve_website_gallery(&site(), &card, &[])
            .unwrap_err()
            .code,
        "local_not_public"
    );
}
#[test]
fn embedding_restricts_origins_and_escapes_user_visible_html() {
    let mut s = site();
    s["embedding"] = json!({"pageId":"start","mode":"selected","presentation":"full","origins":["https://EXAMPLE.test/","https://example.test"],"height":360});
    assert_eq!(
        website_frame_ancestors(&s["embedding"]).unwrap(),
        "https://example.test"
    );
    let html = website_embed_code(&s, "https://host.test/collection/").unwrap();
    assert!(html.contains("https://host.test/collection/embed/"));
    assert!(html.contains("Studio &lt;&amp;&gt;"));
    s["embedding"]["origins"] = json!(["https://example.test/path"]);
    assert_eq!(website_routes(&s).unwrap_err().code, "invalid_embedding");
}

fn with_slugs(a: &str, b: &str) -> Value {
    let mut s = site();
    for (id, slug) in [("first", a), ("second", b)] {
        s["pages"].as_array_mut().unwrap().push(json!({"id":id,"kind":"page","slug":slug,
        "state":"ready","title":id,"revision":1,"order":1,"websiteId":"site","workspaceId":"w","documentId":id}));
    }
    s
}

#[test]
fn restore_published_urls_once_in_latest_release_order() {
    let mut candidate = with_slugs("light", "shadow");
    let mut newest = with_slugs("study", "shadow");
    newest["redirects"] = json!([{"from":"Notes","to":"/study","status":308}]);
    let older = with_slugs("light", "study");
    let draft = with_slugs("unreleased", "shadow");
    let result = website_historical_redirects(&candidate, Some(&draft), &[newest, older]).unwrap();
    assert_eq!(
        json!(result),
        json!([
            {"from":"/study/","to":"/light/","status":301},
            {"from":"/notes/","to":"/light/","status":301}
        ])
    );
    candidate["redirects"] = json!(result);
    website_routes(&candidate).unwrap();
}

#[test]
fn preserve_manual_redirect_metadata_and_retire_obsolete_aliases() {
    let mut candidate = with_slugs("renamed", "old");
    let mut prior = with_slugs("source", "unchanged");
    prior["redirects"] = json!([{"from":"Old","to":"/source","status":301},
        {"from":"Legacy","to":"/source","status":308,"note":"manual"}]);
    candidate["redirects"] = prior["redirects"].clone();
    let result = website_historical_redirects(&candidate, Some(&prior), &[]).unwrap();
    assert_eq!(
        json!(result),
        json!([{"from":"/legacy/","to":"/renamed/","status":308,"note":"manual"}])
    );
}
#[test]
fn previous_revision_is_bound_to_this_site_and_workspace() {
    let site = with_slugs("one", "two");
    for field in ["workspaceId", "id"] {
        let mut foreign = with_slugs("wrong", "place");
        foreign[field] = json!("foreign");
        assert_eq!(
            website_historical_redirects(&site, Some(&foreign), &[])
                .unwrap_err()
                .code,
            "foreign_reference"
        );
        assert!(
            website_historical_redirects(&site, None, &[foreign])
                .unwrap()
                .is_empty()
        );
    }
}
