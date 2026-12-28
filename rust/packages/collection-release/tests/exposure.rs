use serde_json::{Value, json};
use ubeeq_collection_release::{exposure, instant, plans};

const NOW: &str = "2026-10-06T12:00:00.250Z";
fn baseline() -> Value {
    json!({"schemaVersion":1,"revision":2,"tenantId":"tenant","creatorId":"editor","collectionId":"collection",
    "initialized":true,"releasedWorkIds":["one"],"evidence":[{"workId":"one","destinationKey":"page","contentRevision":"rev1","evidenceReference":"prior"}],
    "reservations":[{"releaseId":"mine","kind":"additions","workIds":["two"]},{"releaseId":"theirs","kind":"additions","workIds":["three"]}],
    "initialClaimReleaseId":"mine","protected":{"marker":true}})
}

#[test]
fn finishing_is_local_and_replayable() {
    let before = baseline();
    let after = exposure::finish(&before, 2, "mine").unwrap();
    assert_eq!(after["revision"], 3);
    assert_eq!(after["reservations"], json!([before["reservations"][1]]));
    assert!(after.get("initialClaimReleaseId").is_none());
    for key in ["releasedWorkIds", "evidence", "protected"] {
        assert_eq!(after[key], before[key]);
    }
    assert_eq!(exposure::finish(&after, 3, "mine").unwrap(), after);
    assert_eq!(
        exposure::finish(&before, 2, "theirs").unwrap()["initialClaimReleaseId"],
        "mine"
    );
    assert_eq!(before, baseline());
}

#[test]
fn reject_stale_unreviewed_or_ambiguous_reservations() {
    let mut b = baseline();
    assert_eq!(
        exposure::finish(&b, 3, "mine").unwrap_err().code,
        "GENERATION_CONFLICT"
    );
    b["initialized"] = json!(false);
    assert_eq!(
        exposure::finish(&b, 2, "mine").unwrap_err().code,
        "REVIEW_REQUIRED"
    );
    b["initialized"] = json!(true);
    b["reservations"][1]["releaseId"] = json!("mine");
    assert!(exposure::finish(&b, 2, "mine").is_err());
    assert!(exposure::record(&b, 2, "mine", &[], &[], instant(NOW).unwrap()).is_err());
    b["reservations"] = json!([]);
    b["creatorId"] = json!(" ");
    assert!(exposure::finish(&b, 2, "mine").is_err());
}

#[test]
fn never_round_a_revision_in_a_json_consumer() {
    let mut b = baseline();
    b["revision"] = json!(9_007_199_254_740_991u64);
    assert!(exposure::finish(&b, 9_007_199_254_740_991, "mine").is_err());
    assert_eq!(
        exposure::finish(&b, 9_007_199_254_740_991, "already-finished").unwrap(),
        b
    );
}

#[test]
fn cancellation_closes_send_claims_without_erasing_history() {
    let before = json!({"planId":"plan","revision":7,"generation":4,"behaviour":"automatic","gateState":"active",
        "materialization":{"state":"materialized","announcementId":"notice"},"holds":[],"latePolicy":{"mode":"hold","maximumLatenessMs":0},"receipts":["delivered"]});
    let after = plans::cancel(&before, 7, NOW).unwrap();
    assert_eq!(after["revision"], 8);
    assert_eq!(after["updatedAt"], NOW);
    for key in ["receipts", "materialization", "generation", "holds"] {
        assert_eq!(after[key], before[key]);
    }
    assert_eq!(
        plans::logical_row(&after).unwrap(),
        json!({"logicalRowId":"plan","planId":"plan","announcementId":"notice","gateState":"cancelled","displayStatus":"Cancelled"})
    );
    let mut input = json!({"plan":before,"step":{"generation":4,"state":"pending","dueAt":NOW},"now":NOW,
        "expectedRevision":7,"expectedGeneration":4,"authorizationValid":true,"featureEnabled":true,
        "policyAllowed":true,"sourceAvailable":true,"linksAvailable":true});
    plans::check_send(&input).unwrap();
    input["plan"] = after;
    input["expectedRevision"] = json!(8);
    assert_eq!(
        plans::check_send(&input).unwrap_err().code,
        "GENERATION_CONFLICT"
    );
    assert!(plans::cancel(&input["plan"], 7, NOW).is_err());
    assert!(plans::cancel(&input["plan"], 8, "not-a-date").is_err());
}

#[test]
fn initial_owner_blocks_other_proposals_and_replay_keeps_its_scope() {
    let empty =
        exposure::initialize("t", "c", "s", false, &[], &[], instant(NOW).unwrap()).unwrap();
    let first = exposure::reserve(&empty, 0, "first", &["new", "later"], &[]).unwrap();
    assert_eq!(first["reservation"]["kind"], "initial");
    let next = &first["baseline"];
    assert_eq!(next["revision"], 1);
    assert_eq!(next["initialClaimReleaseId"], "first");
    assert_eq!(
        exposure::reserve(next, 1, "first", &["other"], &[]).unwrap(),
        first
    );
    let behind = exposure::reserve(next, 1, "second", &["other"], &[]).unwrap();
    assert_eq!(behind["blockingReleaseIds"], json!(["first"]));
    assert_eq!(behind["baseline"], *next);
    let released = exposure::finish(next, 1, "first").unwrap();
    assert_eq!(
        exposure::reserve(&released, 2, "second", &["new"], &[]).unwrap()["reservation"]["kind"],
        "initial"
    );
    assert_eq!(empty["revision"], 0);
}

#[test]
fn preserve_component_order_and_wait_for_every_overlap() {
    let mut b = baseline();
    b.as_object_mut().unwrap().remove("initialClaimReleaseId");
    let old = exposure::reserve(&b, 2, "next", &["one"], &[("one", "rev1")]).unwrap();
    assert_eq!(old["state"], "noop");
    let both = exposure::reserve(&b, 2, "next", &["three", "four", "two"], &[]).unwrap();
    assert_eq!(both["blockingReleaseIds"], json!(["mine", "theirs"]));
    assert_eq!(both["baseline"], b);
    let eligible = exposure::reserve(
        &b,
        2,
        "next",
        &["one", "four"],
        &[("one", "rev1"), ("four", "a"), ("one", "rev2")],
    )
    .unwrap();
    assert_eq!(
        eligible["reservation"],
        json!({"releaseId":"next","kind":"additions","workIds":["one","four"]})
    );
    for field in ["releasedWorkIds", "evidence", "protected"] {
        assert_eq!(eligible["baseline"][field], b[field]);
    }
}

#[test]
fn incomplete_history_does_not_authorize_a_fresh_release() {
    let now = instant(NOW).unwrap();
    let unproved = exposure::initialize("t", "c", "s", true, &[], &[], now).unwrap();
    assert_eq!(
        exposure::reserve(&unproved, 0, "a", &["one"], &[])
            .unwrap_err()
            .code,
        "REVIEW_REQUIRED"
    );
    assert!(exposure::initialize("t", " ", "s", false, &[], &[], now).is_err());
    let mut b = baseline();
    assert_eq!(
        exposure::reserve(&b, 1, "a", &["one"], &[])
            .unwrap_err()
            .code,
        "GENERATION_CONFLICT"
    );
    assert!(exposure::reserve(&b, 2, "mine", &["one", "one"], &[]).is_err());
    b["reservations"][1]["releaseId"] = json!("mine");
    assert!(exposure::reserve(&b, 2, "mine", &["one"], &[]).is_err());
    let mut full = exposure::initialize("t", "c", "s", false, &[], &[], now).unwrap();
    let max = 9_007_199_254_740_991u64;
    full["revision"] = json!(max);
    assert!(exposure::reserve(&full, max, "new", &["one"], &[]).is_err());
    assert_eq!(
        exposure::reserve(&full, max, "new", &[], &[]).unwrap()["state"],
        "noop"
    );
}
