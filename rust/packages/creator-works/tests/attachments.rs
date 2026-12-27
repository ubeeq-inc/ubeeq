use serde_json::{Value, json};
use ubeeq_creator_works::{
    Error, Scope,
    attachments::{Attachment, Replacement},
};

fn work() -> Value {
    json!({"tenantId":"tenant","creatorId":"author","workId":"w","revision":7,"primaryAssetId":"a","status":"draft","extra":{"notes":"keep"}})
}

fn asset(id: &str) -> Value {
    json!({"tenantId":"tenant","creatorId":"author","assetId":id,"kind":"image","status":"ready","checksumSha256":format!("checksum-{id}"),"storage":{"verified":true}})
}
fn linked(id: &str, position: u64) -> Value {
    let mut a = asset(id);
    a["attachment"] = json!({"tenantId":"tenant","workId":"w","assetId":id,"position":position,"role":if position==0 {"primary"}else{"content"},"caption":"keep"});
    a
}

fn plan(
    work: &Value,
    rows: &[Value],
    next: &Value,
    old: Option<&str>,
) -> Result<Attachment, Error> {
    let checksum = format!("checksum-{}", old.unwrap_or(""));
    Scope {
        tenant: "tenant",
        creator: "author",
        allowed: true,
    }
    .inventory([work])?
    .attach(
        "w",
        rows,
        next,
        old.map(|id| Replacement {
            asset_id: id,
            checksum: &checksum,
            revision: 7,
        }),
        "now",
        |a| a["storage"]["verified"] == true,
    )
}

#[test]
fn only_the_reviewed_link_changes_and_the_original_is_retained() {
    let rows = [linked("a", 0), linked("b", 6)];
    for (old, primary, position) in [("a", "next", 0), ("b", "a", 6)] {
        let p = plan(&work(), &rows, &asset("next"), Some(old)).unwrap();
        assert_eq!(p.work["primaryAssetId"], primary);
        assert_eq!(p.previous_revision, 7);
        assert_eq!(p.work["revision"], 8);
        assert_eq!(p.work["extra"], work()["extra"]);
        assert_eq!(p.link["position"], position);
        assert_eq!(p.link["caption"], "keep");
        assert_eq!(p.link["assetId"], "next");
        let retained = p.superseded.unwrap();
        assert_eq!(retained["assetId"], old);
        assert_eq!(retained["replacedByAssetId"], "next");
        assert_eq!(retained["caption"], "keep");
    }
    assert_eq!(rows, [linked("a", 0), linked("b", 6)]);
    let mut missing = work();
    missing.as_object_mut().unwrap().remove("primaryAssetId");
    let p = plan(&missing, &rows, &asset("next"), Some("a")).unwrap();
    assert_eq!(p.work["primaryAssetId"], "next");
}

#[test]
fn stale_or_superseded_reviews_cannot_commit() {
    for (path, bad) in [
        ("/status", json!("pending")),
        ("/checksumSha256", json!("changed")),
        ("/deletedAt", json!("now")),
        ("/replacedByAssetId", json!("used")),
        ("/attachment/replacedByAssetId", json!("used")),
        ("/kind", json!("video")),
    ] {
        let mut a = linked("a", 0);
        if path.starts_with("/attachment") {
            a["attachment"]["replacedByAssetId"] = bad;
        } else {
            a[&path[1..]] = bad;
        }
        assert_eq!(
            plan(&work(), &[a], &asset("next"), Some("a")),
            Err(Error::RevisionConflict)
        );
    }
    for (key, value) in [("revision", json!(8)), ("status", json!("archived"))] {
        let mut w = work();
        w[key] = value;
        assert_eq!(
            plan(&w, &[linked("a", 0)], &asset("next"), Some("a")),
            Err(Error::RevisionConflict)
        );
    }
    assert!(plan(&work(), &[], &asset("next"), Some("a")).is_err());
}

#[test]
fn reject_foreign_ambiguous_or_unverified_inputs() {
    for (path, v) in [
        ("/tenantId", "else"),
        ("/creatorId", "else"),
        ("/attachment/workId", "else"),
        ("/attachment/assetId", "other"),
        ("/attachment/tenantId", "else"),
    ] {
        let mut bad = linked("a", 0);
        *bad.pointer_mut(path).unwrap() = json!(v);
        assert_eq!(
            plan(&work(), &[bad], &asset("next"), None),
            Err(Error::InvalidRecord)
        );
    }
    let old = linked("a", 0);
    assert!(plan(&work(), &[old.clone(), old.clone()], &asset("next"), None).is_err());
    assert!(plan(&work(), &[old], &asset("a"), None).is_err());
    let mut next = asset("next");
    next["storage"]["verified"] = json!(false);
    assert!(plan(&work(), &[], &next, None).is_err());
    for key in ["creatorId", "tenantId"] {
        let mut next = asset("next");
        next[key] = json!("else");
        assert!(plan(&work(), &[], &next, None).is_err());
    }
    let mut deleted = work();
    deleted["status"] = json!("deleted");
    assert_eq!(
        plan(&deleted, &[], &asset("next"), None),
        Err(Error::Missing)
    );
}

#[test]
fn positions_and_revisions_stay_exact_for_javascript_consumers() {
    let max = 9_007_199_254_740_991u64;
    assert!(plan(&work(), &[linked("a", max)], &asset("next"), None).is_err());
    let mut w = work();
    w["revision"] = json!(max);
    assert!(plan(&w, &[], &asset("next"), None).is_err());
    let p = plan(&work(), &[linked("a", max - 1)], &asset("next"), None).unwrap();
    assert_eq!(p.link["position"], max);
    assert!(p.superseded.is_none());
}
