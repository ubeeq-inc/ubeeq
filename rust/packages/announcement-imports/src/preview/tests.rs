use super::*;
use crate::privacy;
use crate::{Discovery, Exclusion, Sources, Utc};
use serde_json::{Value, json};

fn spec() -> Value {
    json!({"from":"2026-01-01","to":"2026-02-01","sourceIds":["stream"],"authorIds":["writer"],
        "includeMetadataOnly":false,"includeReplies":false,"includeAttachments":true,
        "includeAttributedMaterial":false,"limits":{"candidates":20,"pages":5,"elapsedMilliseconds":90000}})
}
fn listing(p: Provider) -> VerifiedSources {
    let request = Discovery {
        provider: p,
        cell_id: "cell".into(),
        actor_id: "user".into(),
        tenant_id: "tenant".into(),
        creator_id: "creator".into(),
        authorization_revision: "grant".into(),
        connection_id: "account".into(),
    };
    let source = json!({"provider":p,"connectionId":"account","id":"stream","label":"Archive","authors":[{"id":"writer","label":"Writer"}],
        "revision":"current","containers":[{"kind":"z","id":"one"},{"kind":"a","id":"two"}]});
    request
        .verify(Sources {
            request: request.clone(),
            items: vec![serde_json::from_value(source).unwrap()],
        })
        .unwrap()
}
fn start<'a>(s: &VerifiedSources, window: &'a Value) -> Scan<'a> {
    Scan::new(s, Scope::validate(window, &Utc).unwrap(), None).unwrap()
}
fn entry(id: &str) -> Value {
    json!({"remoteId":id,"snapshot":{"blocks":[{"kind":"text","text":"inert"}],"attachments":[],"layout":[],"tags":["news"],"links":[]},
        "postedAt":"2026-01-01T00:00:00Z","remoteEditedAt":null,"attribution":{"kind":"original","authorId":"writer","displayName":"Writer"},
        "visibility":"restricted","completeness":"full","reasons":[],"retrieval":[{"attachmentId":"a","url":"https://private.invalid/secret"}]})
}
fn page(scan: &Scan<'_>, posts: Vec<Value>, cursor: Option<&str>) -> Response {
    Response {
        request: scan.request().unwrap().clone(),
        page: Page {
            posts: posts
                .into_iter()
                .map(|v| Post::try_from(v).unwrap())
                .collect(),
            cursor: cursor.map(str::to_owned),
            post_cursors: None,
        },
    }
}

#[test]
fn binding_survives_partial_pages_and_drops_retrieval_addresses() {
    let s = listing(Provider::Tumblr);
    let mut scope = spec();
    scope["limits"]["candidates"] = json!(2);
    let scan = start(&s, &scope);
    let mut other = entry("ignored");
    other["attribution"]["authorId"] = json!("someone");
    let response = page(
        &scan,
        vec![
            other,
            entry("one"),
            entry("one"),
            entry("two"),
            entry("three"),
        ],
        Some("5"),
    );
    let scanned = scan.accept(response, 10, &Utc).unwrap();
    assert!(scanned.request().is_none());
    let result = scanned.finish(&s).unwrap();
    assert_eq!((result.examined, result.scanned, result.pages), (4, 5, 1));
    assert_eq!(result.excluded_authors, 1);
    assert_eq!(result.excluded_reasons["author_excluded"], 1);
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.continuation.as_deref(), Some("4"));
    let one = &result.candidates[0];
    assert_eq!(
        one.key,
        r#"["tenant","creator","tumblr","https://api.tumblr.com",[["a","two"],["z","one"]],"one"]"#
    );
    assert!(!one.remote.to_string().contains("secret"));
    assert!(one.remote.get("retrieval").is_none());
}
#[test]
fn continuation_keeps_exact_item_checkpoint_and_an_explicit_metadata_choice() {
    let s = listing(Provider::DeviantArt);
    let mut scope = spec();
    scope["includeMetadataOnly"] = json!(true);
    scope["limits"]["candidates"] = json!(1);
    let mut first = entry("id");
    first["postedAt"] = Value::Null;
    first["providerCursor"] = json!("");
    let scan = start(&s, &scope);
    let mut response = page(&scan, vec![first, entry("b")], Some("end"));
    response.page.post_cursors = Some(vec!["at:one".into(), "at:two".into()]);
    let r = scan
        .accept(response, 100, &Utc)
        .unwrap()
        .finish(&s)
        .unwrap();
    assert_eq!(r.continuation.as_deref(), Some("at:one"));
    let post = &r.candidates[0];
    assert_eq!(post.remote["snapshot"]["blocks"], json!([]));
    assert_eq!(
        post.remote["reasons"],
        json!(["posted_time_unknown_metadata_only"])
    );
    assert_eq!(post.remote["completeness"], "metadata_only");
    assert_eq!(post.remote["providerCursor"], "");
    assert!(post.reason.is_none());
}
#[test]
fn a_preview_cannot_be_rebound_to_another_source_or_reader() {
    let s = listing(Provider::Discord);
    let mut window = spec();
    let first = start(&s, &window);
    assert!(matches!(first.finish(&s), Err(Invalid::Incomplete)));
    for key in ["tenant", "user", "account", "cell", "creator", "revision"] {
        let scan = start(&s, &window);
        let mut other = listing(Provider::Discord);
        match key {
            "tenant" => other.request.tenant_id.push('2'),
            "user" => other.request.actor_id.push('2'),
            "account" => other.request.connection_id.push('2'),
            "cell" => other.request.cell_id.push('2'),
            "creator" => other.request.creator_id.push('2'),
            _ => other.request.authorization_revision.push('2'),
        }
        let response = page(&scan, vec![entry("id")], None);
        assert!(matches!(
            scan.accept(response, 1, &Utc).unwrap().finish(&other),
            Err(Invalid::Authorization)
        ));
    }
    let first = start(&s, &window);
    let wrong = listing(Provider::Tumblr);
    let response = page(&start(&wrong, &window), vec![], None);
    assert!(matches!(
        first.accept(response, 3, &Utc),
        Err(Invalid::Authorization)
    ));
    window["authorIds"] = json!(["unknown"]);
    assert!(matches!(
        Scan::new(&s, Scope::validate(&window, &Utc).unwrap(), None),
        Err(Invalid::Authorization)
    ));
}
#[test]
fn time_limits_unknown_dates_and_ordered_feeds() {
    let s = listing(Provider::Discord);
    let scope = spec();
    let mut old = entry("early");
    old["postedAt"] = json!("2025-12-31");
    let mut undated = entry("undated");
    undated["postedAt"] = Value::Null;
    let scan = start(&s, &scope);
    let response = page(&scan, vec![old.clone(), undated], Some("older"));
    let preview = scan.accept(response, 1, &Utc).unwrap().finish(&s).unwrap();
    assert!(preview.continuation.is_none());
    for obs in preview.candidates {
        assert_eq!(obs.reason, Some(Exclusion::OutsideDateScope))
    }
    let mut item = s.items()[0].clone();
    item.kind = Some(SourceKind::Forum);
    let forum = s
        .request
        .verify(Sources {
            request: s.request.clone(),
            items: vec![item],
        })
        .unwrap();
    let scan = start(&forum, &scope);
    let response = page(&scan, vec![old], Some("older"));
    let scan = scan.accept(response, 1, &Utc).unwrap();
    assert_eq!(scan.request().unwrap().cursor(), Some("older"));
    let response = page(&scan, vec![entry("id")], Some("pending"));
    let preview = scan
        .accept(response, 60_000, &Utc)
        .unwrap()
        .finish(&forum)
        .unwrap();
    assert_eq!(preview.continuation.as_deref(), Some("pending"));
    assert_eq!(preview.examined, 2);
}
#[test]
fn reject_cursors_outside_the_response_and_multi_page_cycles() {
    let s = listing(Provider::Discord);
    let spec = spec();
    let mut scan = start(&s, &spec);
    for cursor in ["a", "b"] {
        let response = page(&scan, vec![], Some(cursor));
        scan = scan.accept(response, 1, &Utc).unwrap()
    }
    let response = page(&scan, vec![entry("b")], Some("a"));
    assert!(matches!(
        scan.accept(response, 2, &Utc),
        Err(Invalid::RepeatedCursor)
    ));
    let scan = start(&s, &spec);
    let mut response = page(&scan, vec![], None);
    response.page.post_cursors = Some(vec!["not-a-post".into()]);
    assert!(matches!(
        scan.accept(response, 0, &Utc),
        Err(Invalid::Cursor)
    ));
}
#[test]
fn reject_credential_links_duplicate_fields_and_untrusted_storage() {
    for v in [
        "https://user:pass@example.test/file",
        "https://example.test/?token=secret",
        "https://example.test/?amp%3Bsig=secret",
        "https://example.test/?to=https%3A%2F%2Fexample.test%2F%3Fx-amz-signature%3Dsecret",
        "https://cdn.discordapp.net/path?hm=private",
        "https://example.test/#to%6ben=secret",
        "data:text/html,test",
    ] {
        assert!(!privacy::reference(v));
    }
    for v in [
        r#"{"access_token":"credential"}"#,
        r#"{"attachments":["https://example.test/photo?size=12"]}"#,
        r#"{"title":"a","title":"b"}"#,
        r#"{"title":"link https://example.test/path?jwt=secret"}"#,
        r#"{"__proto__":true}"#,
    ] {
        assert!(!privacy::source_data(v));
    }
    assert!(privacy::source_data(
        r#"{"link":"photo https://example.test/search?name=topic."}"#
    ));
    assert!(privacy::reference("mailto:example@example.test"));
    assert!(!privacy::reference(
        "mailto:example@example.test?test=header%0Dcc"
    ));
    assert!(!privacy::media("https://cdn.example.test/a?download=1"));
    let s = listing(Provider::Discord);
    let scope = spec();
    for (path, value) in [
        ("/postedAt", json!("not-a-date")),
        ("/attribution/displayName", json!({"token":"secret"})),
        (
            "/snapshot/attachments",
            json!([{"id":"a","kind":"source_attachment","position":0,"mediaType":"file","archive":"archived","managedAssetId":"alien"}]),
        ),
        (
            "/snapshot/blocks",
            json!([{"kind":"text","text":"🌙","formatting":[{"type":"a","start":0,"end":2}]}]),
        ),
        (
            "/snapshot/layout",
            json!([{"kind":"rows","blockIndexes":[1]}]),
        ),
        (
            "/snapshot/links",
            json!(["https://example.test/?session=secret"]),
        ),
        (
            "/snapshot/blocks",
            json!([{"kind":"text","text":"ok","credential":"secret"}]),
        ),
    ] {
        let mut v = entry("a");
        *v.pointer_mut(path).unwrap() = value;
        let scan = start(&s, &scope);
        let response = page(&scan, vec![v], None);
        assert!(
            matches!(scan.accept(response, 1, &Utc), Err(Invalid::Post)),
            "{path}"
        );
    }
}
