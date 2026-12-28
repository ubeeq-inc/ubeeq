use serde_json::{Value, json};
use ubeeq_creator_collections::{
    Scope,
    plan::{Comparison, InvalidPlan},
};

fn input() -> Value {
    json!({
        "mapping":{"id":"map","authority":"platform","scope":"released","enabled":true,"selections":[],
            "revision":1,"generation":2,"removalPolicy":"review","reconciliation":"exact"},
        "inputs":{"membership":1,"metadata":3,"release":4,"access":5,"mapping":1,"generation":2,"capability":7},
        "capabilities":{"listMembership":true,"completeMembership":true,"addMembership":false,
            "removeMembership":false,"membershipMayChangeAccess":true,"revision":7,"freshnessMs":300000},
        "observation":{"id":"scan","mappingId":"map","complete":true,"source":"api","observedAt":"2026-12-31T23:55:00.123Z",
            "publicationIds":["b","a","b"],"resolvedWorks":[{"publicationId":"a","workId":"kept"},{"publicationId":"b","workId":"added"}]},
        "members":[{"workId":"kept","released":true,"publicationId":"a"},{"workId":"removed","released":true,"publicationId":"c"}]
    })
}

fn plan(v: &Value) -> Result<Value, InvalidPlan> {
    Scope::authorize("tenant", "creator", true)
        .unwrap()
        .plan_destination(Comparison {
            id: "plan",
            mapping: &v["mapping"],
            inputs: &v["inputs"],
            capabilities: &v["capabilities"],
            observation: &v["observation"],
            members: v["members"].as_array().unwrap(),
            now: "2027-01-01T00:00:00.123Z",
        })
}

#[test]
fn boundary_is_inclusive_and_inbound_never_changes_the_source() {
    let result = plan(&input()).unwrap();
    assert_eq!(result["expiresAt"], "2027-01-01T00:00:00.123Z");
    assert_eq!(result["inboundAdditions"], json!(["added"]));
    assert_eq!(result["inboundRemovals"], json!(["removed"]));
    assert_eq!(result["removals"], json!([]));
    assert_eq!(result["additions"], json!([]));
    assert_eq!(result["effects"], json!(["membership", "access"]));
}

#[test]
fn incomplete_unresolved_or_stale_sources_never_imply_local_removals() {
    for (field, value) in [
        ("complete", json!(false)),
        ("observedAt", json!("2026-12-31T23:55:00.122Z")),
        ("observedAt", json!("2027-01-01T00:00:00.124Z")),
        (
            "resolvedWorks",
            json!([{"publicationId":"a","workId":"kept"}]),
        ),
    ] {
        let mut v = input();
        v["observation"][field] = value;
        let result = plan(&v).unwrap();
        assert_eq!(result["exact"], false);
        assert_eq!(result["inboundRemovals"], json!([]));
    }
}
#[test]
fn an_exact_review_prompt_is_never_a_remote_removal() {
    let mut v = input();
    v["members"][1]["workId"] = json!("added");
    let result = plan(&v).unwrap();
    assert_eq!(
        result["manualSteps"],
        json!(["Review membership removals."])
    );
    assert_eq!(result["removals"], json!([]));
    assert_eq!(result["inboundRemovals"], json!([]));
    assert_eq!(result["exact"], true);
    v["observation"]["source"] = json!("manual");
    assert_eq!(plan(&v).unwrap()["exact"], false);
}

#[test]
fn selection_cannot_bypass_release_or_replace_missing_members() {
    let mut v = input();
    v["mapping"]["authority"] = json!("native");
    v["mapping"]["scope"] = json!("selected");
    v["mapping"]["selections"] = json!([{"workId":"removed","publicationId":"override"},{"workId":"gone"},{"workId":"kept","publicationId":"private"}]);
    v["members"][0]["released"] = json!(false);
    let result = plan(&v).unwrap();
    assert_eq!(result["intendedPublicationIds"], json!(["override"]));
    assert_eq!(result["blocked"][0]["workId"], "gone");
    assert_eq!(result["excluded"][0]["workId"], "kept");
    assert_eq!(result["comparison"], "unresolved");
}

#[test]
fn mismatched_scope_revision_or_ambiguous_evidence_is_rejected() {
    for (pointer, value) in [
        ("/mapping/enabled", json!(false)),
        ("/inputs/capability", json!(8)),
        ("/inputs/generation", json!(1)),
        ("/observation/mappingId", json!("other")),
        ("/observation/observedAt", json!("invalid")),
        ("/capabilities/freshnessMs", json!(0)),
        (
            "/mapping/selections",
            json!([{"workId":"kept"},{"workId":"kept"}]),
        ),
        (
            "/observation/resolvedWorks",
            json!([{"publicationId":"a","workId":"k"},{"publicationId":"a","workId":"m"}]),
        ),
    ] {
        let mut v = input();
        *v.pointer_mut(pointer).unwrap() = value;
        assert_eq!(plan(&v), Err(InvalidPlan));
    }
    for pointer in [
        "/mapping",
        "/observation",
        "/members/0",
        "/observation/resolvedWorks/0",
    ] {
        let mut v = input();
        v.pointer_mut(pointer).unwrap()["creatorId"] = json!("other");
        assert_eq!(plan(&v), Err(InvalidPlan));
    }
    let mut v = input();
    v["observation"]["tenantId"] = json!("other");
    assert_eq!(plan(&v), Err(InvalidPlan));
}
