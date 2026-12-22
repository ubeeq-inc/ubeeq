use serde_json::{Value, json};
use ubeeq_collection_release::{
    InvalidInput, evaluate, instant,
    observations::{Copy, Scope, Website},
};

// Computed with publicationIdentityHash on the named gallery and on
// [gallery revision, publication id, work revision], respectively.
const GALLERY: &str = "c103b3d0a265dd3ae574e7ae1cbefbd3e7be35bdb4455b259e0055658dea2dda";
const ACTIVE: &str = "62d2053348a753272e9555a159e64d868c803b4f44e0298804c80873ab77a634";
const NOW: &str = "2026-10-12T18:30:00.050Z";
const LINK: &str = "https://pages.example.test/press/galleries/collections/y-26/caf%C3%A9/";
fn fixture() -> Value {
    json!({
        "publication":{"publicationId":"p","workId":"w","tenantId":"t","creatorId":"c",
            "providerData":{"websiteSelection":{"ownerId":"owner","targetId":"target","galleryId":"season","websiteId":"site"}}},
        "target":{"id":"target","workspaceId":"owner","websiteId":"site","accountId":"a","connectionId":"link",
            "activeAttemptId":"attempt","serving":"active","publicUrl":"https://pages.example.test/press","config":{"key":"secret-data"}},
        "attempt":{"id":"attempt","workspaceId":"owner","targetId":"target","accountId":"a","intentId":"intent",
            "state":"published","verification":{"publicConfirmed":true},"updatedAt":"2026-10-12T13:00:00.050Z"},
        "intent":{"id":"intent","workspaceId":"owner","websiteId":"site","planId":"plan","operation":"publish","attemptIds":["attempt"]},
        "plan":{"id":"plan","workspaceId":"owner","websiteId":"site","targets":[{"id":"target","accountId":"a"}],"snapshotReference":"frozen"},
        "snapshot":{"website":{"workspaceId":"owner","id":"site","namedGalleries":[{"id":"year","slug":"Y-26"},
            {"id":"season","slug":"Café","kind":"works","access":"free","parentId":"year","publicationIds":["p"]}]},
            "galleries":[{"workId":"w","publicationId":"p","revision":7}]}
    })
}
fn requirement() -> Value {
    json!({"resultId":"result","kind":"website","deploymentRevision":ACTIVE,"collectionRevision":GALLERY,
        "contentRevision":"7","audience":"free","publicationId":"p","workId":"w","placementId":"season","required":true,
        "target":{"provider":"website","postType":"gallery:season","targetId":"target","connectionId":"link","accountId":"a"}})
}
fn read(f: &Value) -> Result<Value, InvalidInput> {
    let r = requirement();
    Copy::new(
        Scope {
            tenant: "t",
            creator: "c",
            collection: "group",
            release: "release",
        },
        &r,
        NOW,
    )?
    .website(
        &f["publication"],
        Website {
            target: &f["target"],
            attempt: f.get("attempt"),
            intent: f.get("intent"),
            plan: f.get("plan"),
            snapshot: f.get("snapshot").map(|s| ("frozen", s)),
        },
    )
}
fn ready(observation: &Value) -> bool {
    evaluate(
        "release",
        &[requirement()],
        std::slice::from_ref(observation),
        &json!({"mode":"all_required"}),
        &[],
        instant(NOW).unwrap(),
    )
    .unwrap()
    .ready
}
#[test]
fn public_evidence_uses_the_deployed_gallery_and_work_revision() {
    let value = read(&fixture()).unwrap();
    assert!(ready(&value), "{value}");
    assert_eq!(value["evidence"]["activeDeploymentRevision"], ACTIVE);
    assert_eq!(value["evidence"]["durableUrl"], LINK);
    assert!(!value.to_string().contains("secret-data"));
}
#[test]
fn moved_or_unverified_copy_cannot_confirm() {
    for (key, value) in [
        ("/target/serving", json!("suspended")),
        ("/target/connectionId", json!("new")),
        ("/attempt/state", json!("failed")),
        ("/attempt/verification/publicConfirmed", json!(false)),
        ("/intent/operation", json!("unpublish")),
        (
            "/snapshot/website/namedGalleries/1/access",
            json!("private"),
        ),
        (
            "/snapshot/website/namedGalleries/1/publicationIds",
            json!([]),
        ),
        ("/snapshot/galleries/0/revision", json!(8)),
        ("/snapshot/galleries/0/workId", json!("other")),
    ] {
        let mut f = fixture();
        *f.pointer_mut(key).unwrap() = value;
        assert!(!ready(&read(&f).unwrap()), "{key}");
    }
    let mut f = fixture();
    for key in ["snapshot", "plan", "intent", "attempt"] {
        f.as_object_mut().unwrap().remove(key);
        assert!(!ready(&read(&f).unwrap()), "{key}");
    }
}
#[test]
fn reject_an_unbound_document_at_every_step() {
    for key in [
        "/publication/creatorId",
        "/publication/providerData/websiteSelection/ownerId",
        "/target/websiteId",
        "/target/id",
        "/target/activeAttemptId",
        "/attempt/workspaceId",
        "/attempt/targetId",
        "/attempt/intentId",
        "/intent/attemptIds/0",
        "/intent/websiteId",
        "/intent/planId",
        "/plan/workspaceId",
        "/plan/targets/0/accountId",
        "/plan/snapshotReference",
        "/snapshot/website/id",
        "/snapshot/website/workspaceId",
    ] {
        let mut f = fixture();
        *f.pointer_mut(key).unwrap() = json!("other");
        assert_eq!(read(&f), Err(InvalidInput), "{key}");
    }
    for path in ["/snapshot/galleries", "/snapshot/website/namedGalleries"] {
        let mut f = fixture();
        let list = f.pointer_mut(path).unwrap().as_array_mut().unwrap();
        list.push(list.last().unwrap().clone());
        assert_eq!(read(&f), Err(InvalidInput));
    }
}
#[test]
fn omit_ambiguous_or_private_links() {
    for (key, value) in [
        (
            "/target/publicUrl",
            "https://pages.example.test/?token=secret-data",
        ),
        (
            "/target/publicUrl",
            "https://agent:secret-data@pages.example.test",
        ),
        ("/snapshot/website/namedGalleries/1/slug", "../secret-data"),
        ("/snapshot/website/namedGalleries/0/slug", "PRN"),
    ] {
        let mut f = fixture();
        *f.pointer_mut(key).unwrap() = json!(value);
        let row = read(&f).unwrap();
        assert!(!ready(&row));
        assert!(row["evidence"].get("durableUrl").is_none());
        assert!(!row.to_string().contains("secret-data"));
    }
}
