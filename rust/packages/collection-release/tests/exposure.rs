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
