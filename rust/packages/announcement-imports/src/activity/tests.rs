use super::*;
use crate::{Provider, Sources};
use serde_json::{Value, json};

fn listing(rev: &str, author: &str, mutate: impl FnOnce(&mut Discovery)) -> VerifiedSources {
    let mut request = Discovery {
        tenant_id: "tenant".into(),
        cell_id: "cell".into(),
        creator_id: "creator".into(),
        actor_id: "manager".into(),
        connection_id: "connection".into(),
        provider: Provider::Tumblr,
        authorization_revision: "membership".into(),
    };
    mutate(&mut request);
    let source: Source = serde_json::from_value(json!({
        "id":"blog","connectionId":request.connection_id,"creatorId":request.creator_id,
        "provider":request.provider,"label":"Posts","containers":[{"id":"blog","kind":"blog"}],
        "authors":[{"id":author,"label":"Contributor"}],"revision":rev
    }))
    .unwrap();
    request
        .verify(Sources {
            request: request.clone(),
            items: vec![source],
        })
        .unwrap()
}
fn sources() -> VerifiedSources {
    listing("grant", "author", |_| {})
}
fn target() -> Target {
    Target {
        source_id: "blog".into(),
        author_id: "author".into(),
        remote_id: "post".into(),
        source_url: Some("https://example.test/post".into()),
        provider_cursor: Some("checkpoint".into()),
        cursor: Some("previous".into()),
    }
}
fn item() -> Value {
    json!({"id":"item","kind":"reply","author":"Reader","text":"Hi","at":"2025-01-03T20:30:00Z","url":"https://example.test/reply"})
}
fn payload() -> Value {
    json!({"counts":{"total":8,"likes":3,"replies":2,"reblogs":3,"reactions":[{"count":1,"emoji":"✨"}]},"items":[item(),
    {"id":"two","kind":"reaction","author":"Ada","authorId":"a","emoji":"✨","reactionType":"burst"}],"nextCursor":"next"})
}
fn read(request: Request, value: Value) -> Response {
    Response {
        request,
        page: serde_json::from_value(value).unwrap(),
    }
}
fn rejected(value: Value) -> Invalid {
    let req = Request::new(&sources(), target()).unwrap();
    req.verify(read(req.clone(), value), &sources())
        .err()
        .unwrap()
}
#[test]
fn wire_data_excludes_private_context_and_retains_counts() {
    let listed = sources();
    let req = Request::new(&listed, target()).unwrap();
    assert_eq!(req.source().id, "blog");
    assert_eq!(req.discovery().tenant_id, "tenant");
    assert_eq!(req.target().remote_id, "post");
    let page = req
        .verify(read(req.clone(), payload()), &sources())
        .unwrap();
    assert_eq!(serde_json::to_value(page).unwrap(), payload());
    let listing = serde_json::to_value(listed).unwrap();
    assert_eq!(listing.as_object().unwrap().len(), 1);
    assert!(listing["items"].is_array());
}
#[test]
fn mismatched_binding_before_or_after_the_read_never_yields_a_page() {
    let req = Request::new(&sources(), target()).unwrap();
    for current in [
        listing("grant", "author", |s| s.actor_id.push('2')),
        listing("grant", "author", |s| s.creator_id.push('2')),
        listing("grant", "author", |s| s.tenant_id.push('2')),
        listing("grant", "author", |s| s.connection_id.push('2')),
        listing("grant", "author", |s| s.cell_id.push('2')),
        listing("grant", "author", |s| s.provider = Provider::Discord),
        listing("grant", "author", |s| s.authorization_revision.push('2')),
        listing("rotated", "author", |_| {}),
    ] {
        let other = Request::new(&current, target()).unwrap();
        assert_eq!(
            req.verify(read(other, payload()), &sources()).err(),
            Some(Invalid::Authorization)
        );
        assert_eq!(
            req.verify(read(req.clone(), payload()), &current).err(),
            Some(Invalid::Authorization)
        );
    }
    let revoked = listing("grant", "other", |_| {});
    assert_eq!(
        Request::new(&revoked, target()).err(),
        Some(Invalid::Authorization)
    );
    assert_eq!(
        req.verify(read(req.clone(), payload()), &revoked).err(),
        Some(Invalid::Authorization)
    );
    for changed in [
        Target {
            remote_id: "other".into(),
            ..target()
        },
        Target {
            cursor: None,
            ..target()
        },
        Target {
            provider_cursor: None,
            ..target()
        },
        Target {
            source_url: None,
            ..target()
        },
    ] {
        let other = Request::new(&sources(), changed).unwrap();
        assert_eq!(
            req.verify(read(other, payload()), &sources()).err(),
            Some(Invalid::Authorization)
        );
    }
}
#[test]
fn refuse_opaque_or_credentialed_links_in_targets_and_activity() {
    for url in [
        "javascript:alert(0)",
        "data:text/plain,a",
        "file:///etc/example",
        "https://name:pass@example.test/post",
        "https://name@example.test",
        "https://example.test/path?access_token=private",
        "https://example.test/file?X-Amz-Signature=private",
        "//example.test",
        "https://example.test/\n",
    ] {
        let bad = Target {
            source_url: Some(url.into()),
            ..target()
        };
        assert_eq!(Request::new(&sources(), bad).err(), Some(Invalid::Target));
        let mut body = payload();
        body["items"][0]["url"] = json!(url);
        assert_eq!(rejected(body), Invalid::Page);
    }
}
#[test]
fn reject_bad_counts_lists_and_cursor_loops() {
    let mut body = payload();
    body["counts"]["total"] = json!(9_007_199_254_740_992u64);
    assert_eq!(rejected(body), Invalid::Page);
    let mut body = payload();
    body["items"] = json!([item(), item()]);
    assert_eq!(rejected(body), Invalid::Page);
    let mut body = payload();
    body["nextCursor"] = json!("previous");
    assert_eq!(rejected(body), Invalid::RepeatedCursor);
    let mut body = payload();
    body["nextCursor"] = json!("x".repeat(2049));
    assert_eq!(rejected(body), Invalid::Page);
    let mut body = payload();
    body["items"][0]["credential"] = json!("private");
    assert!(serde_json::from_value::<Page>(body).is_err());
    let mut body = payload();
    body["items"][0]["kind"] = json!("unrecognized");
    assert!(serde_json::from_value::<Page>(body).is_err());
}
#[test]
fn byte_and_item_limits_include_json_escaping() {
    let mut body = payload();
    body["items"] = Value::Array(
        (0..500)
            .map(|i| json!({"id":i.to_string(),"author":"Reader","kind":"like"}))
            .collect(),
    );
    let req = Request::new(&sources(), target()).unwrap();
    assert!(
        req.verify(read(req.clone(), body.clone()), &sources())
            .is_ok()
    );
    body["items"].as_array_mut().unwrap().push(item());
    assert_eq!(rejected(body), Invalid::TooLarge);
    let mut body = payload();
    body["items"][0]["text"] = json!("\n".repeat(524288));
    assert_eq!(rejected(body), Invalid::TooLarge);
}
