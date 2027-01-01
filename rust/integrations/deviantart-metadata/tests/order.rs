use serde_json::{Value, json};
use ubeeq_deviantart_metadata::order::{Inventory, Kind, Readiness, Scope, plan, readiness};

fn scope() -> Scope<'static> {
    Scope {
        tenant: "space",
        creator: "artist",
        account: "account",
    }
}
fn inputs() -> Value {
    json!({
        "externalAccountId":"account","requestId":"order",
        "entries":[
            {"workId":"w2","publicationId":"p2","galleryIds":["new","new","featured","other"],"dependencyJobIds":["upload"]},
            {"workId":"w1","publicationId":"p1","galleryIds":["new","featured"]}
        ]
    })
}
fn rows() -> Value {
    json!({
        "works":[{"workId":"w1","creatorId":"artist","status":"published"},{"workId":"w2","creatorId":"artist","status":"draft"}],
        "publications":[
            {"publicationId":"p1","workId":"w1","creatorId":"artist","destination":"deviantart","integrationAccountId":"account","status":"live","remoteId":"a"},
            {"publicationId":"p2","workId":"w2","creatorId":"artist","destination":"deviantart","integrationAccountId":"account","status":"live","remoteId":"b"}
        ],
        "links":[
            {"externalPublicationId":"p1","externalContentId":"a","syncStatus":"active","assetId":"w1","externalAccountId":"account"},
            {"externalPublicationId":"p2","externalContentId":"b","syncStatus":"active","assetId":"w2","externalAccountId":"account"}
        ],
        "galleries":[
            {"externalCollectionExternalId":"featured","name":"  FEATURED "},
            {"externalCollectionExternalId":"new","name":"Recent"},
            {"externalCollectionExternalId":"other","name":"Other"}
        ],
        "jobs":[
            {"externalSyncJobId":"upload","type":"publish","status":"successful","createdAt":"2026-01-02","payload":{"externalPublicationId":"p2"}},
            {"externalSyncJobId":"older","type":"gallery_order","createdAt":"2026-01-01","status":"successful","payload":{"galleryId":"new"}},
            {"externalSyncJobId":"prior","type":"gallery_order","createdAt":"2026-01-03","status":"successful","payload":{"galleryId":"new"}},
            {"externalSyncJobId":"edit","type":"remote_update","createdAt":"2026-01-04","status":"queued","payload":{"externalPublicationId":"p1"}}
        ]
    })
}
fn inventory(v: &Value) -> Inventory<'_> {
    Inventory {
        works: v["works"].as_array().unwrap(),
        publications: v["publications"].as_array().unwrap(),
        jobs: v["jobs"].as_array().unwrap(),
        galleries: v["galleries"].as_array().unwrap(),
    }
}
fn job(v: &Value) -> Value {
    let item = plan(scope(), &inputs(), inventory(v)).unwrap().remove(0);
    json!({"type":"gallery_order","status":"processing","createdAt":"2026-01-05","externalAccountId":"account","externalSyncJobId":item.id,"payload":item.payload})
}
fn ready(v: &Value, job: &Value) -> Result<Readiness, ubeeq_deviantart_metadata::order::Error> {
    readiness(scope(), job, inventory(v), v["links"].as_array().unwrap())
}

#[test]
fn first_use_order_and_publication_dependencies_match_the_saved_contract() {
    let rows = rows();
    let mut input = inputs();
    let out = plan(scope(), &input, inventory(&rows)).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].id,
        "gallery-order:c05c9d92fe88f97561ec338ae373164c304d5e57a330596cb39770af797b1cee"
    );
    assert_eq!(
        out[0].payload,
        json!({"creatorId":"artist","workIds":["w2","w1"],"publicationIds":["p2","p1"],
        "previousGalleryOrderId":"prior","dependencyJobIds":["edit","upload"],"requestId":"order",
        "galleryId":"new","galleryLabel":"Recent"})
    );
    input["includeFeatured"] = json!(true);
    let with = plan(scope(), &input, inventory(&rows)).unwrap();
    assert_eq!(with.len(), 2);
    assert_eq!(with[1].payload["featuredOrderMode"], "verified_v1");
    assert_eq!(with[1].payload["galleryId"], "featured");
    input["entries"].as_array_mut().unwrap().pop();
    assert!(plan(scope(), &input, inventory(&rows)).unwrap().is_empty());
}

#[test]
fn validate_all_entries_even_if_one_would_be_skipped() {
    let rows = rows();
    for (path, next) in [
        ("/requestId", json!("")),
        ("/requestId", json!("😀".repeat(76))),
        ("/entries", json!([])),
        ("/entries/0/galleryIds", json!(["unknown"])),
        ("/entries/0/galleryIds", json!(vec!["new"; 101])),
        ("/entries/0/dependencyJobIds", json!(["edit"])),
        ("/entries/0/publicationId", json!("p1")),
        ("/entries/1/workId", json!("w2")),
        ("/externalAccountId", json!("other")),
    ] {
        let mut request = inputs();
        *request.pointer_mut(path).unwrap() = next;
        assert!(plan(scope(), &request, inventory(&rows)).is_err(), "{path}");
    }
    let mut req = inputs();
    req["includeFeatured"] = json!("false");
    assert_eq!(
        plan(scope(), &req, inventory(&rows)).unwrap_err().code,
        Kind::InvalidInput
    );
}

#[test]
fn reject_missing_stale_cross_creator_and_foreign_dependency_evidence() {
    for (path, next) in [
        ("/works/0/creatorId", "other"),
        ("/works/0/status", "deleted"),
        ("/publications/1/integrationAccountId", "another"),
        ("/publications/1/destination", "other"),
        ("/publications/1/status", "removed"),
        ("/galleries/1/name", ""),
    ] {
        let mut rows = rows();
        *rows.pointer_mut(path).unwrap() = json!(next);
        assert!(
            plan(scope(), &inputs(), inventory(&rows)).is_err(),
            "{path}"
        );
    }
    let mut v = rows();
    v["jobs"][0]["externalAccountId"] = json!("other");
    assert!(plan(scope(), &inputs(), inventory(&v)).is_err());
    let mut v = rows();
    let existing = job(&v);
    v["jobs"].as_array_mut().unwrap().push(existing);
    assert!(plan(scope(), &inputs(), inventory(&v)).is_ok());
    let mut other = inputs();
    other["entries"].as_array_mut().unwrap().reverse();
    assert_eq!(
        plan(scope(), &other, inventory(&v)).unwrap_err().code,
        Kind::Conflict
    );
}

#[test]
fn current_writes_and_an_active_predecessor_defer_without_republishing() {
    let mut v = rows();
    let original = job(&v);
    assert!(matches!(
        ready(&v, &original),
        Ok(Readiness::Waiting { .. })
    ));
    v["jobs"][3]["status"] = json!("successful");
    v["jobs"][2]["status"] = json!("processing");
    assert!(matches!(
        ready(&v, &original),
        Ok(Readiness::Waiting { .. })
    ));
    v["jobs"][2]["status"] = json!("successful");
    assert_eq!(
        ready(&v, &original),
        Ok(Readiness::Ready {
            gallery: "new".into(),
            requested: vec!["b".into(), "a".into()]
        })
    );
    v["jobs"][0]["status"] = json!("failed");
    assert_eq!(
        ready(&v, &original).unwrap_err().code,
        Kind::PreflightBlocked
    );
    v["jobs"].as_array_mut().unwrap().push(
        json!({"externalSyncJobId":"newer","type":"remote_update","createdAt":"2026-01-06",
        "status":"successful","payload":{"externalPublicationId":"p2"}}),
    );
    assert!(matches!(ready(&v, &original), Ok(Readiness::Ready { .. })));
}

#[test]
fn no_dispatch_on_rebound_link_or_unapproved_featured_gallery() {
    let mut v = rows();
    v["jobs"][3]["status"] = json!("successful");
    let original = job(&v);
    for status in [
        "failed",
        "successful",
        "cancelled",
        "authentication_required",
        "unknown",
    ] {
        let mut stopped = original.clone();
        stopped["status"] = json!(status);
        assert_eq!(
            ready(&v, &stopped).unwrap_err().code,
            Kind::PreflightBlocked
        );
    }
    for (path, next) in [
        ("/works/1/creatorId", "other"),
        ("/links/1/assetId", "w1"),
        ("/links/1/externalAccountId", "other"),
        ("/links/1/externalContentId", "changed"),
        ("/publications/0/status", "draft"),
        ("/links/0/syncStatus", "missing"),
        ("/galleries/1/name", "Featured"),
        ("/jobs/0/externalSyncJobId", "missing"),
    ] {
        let mut changed = v.clone();
        *changed.pointer_mut(path).unwrap() = json!(next);
        assert_eq!(
            ready(&changed, &original).unwrap_err().code,
            Kind::PreflightBlocked,
            "{path}"
        );
    }
}
