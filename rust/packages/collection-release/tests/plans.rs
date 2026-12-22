use serde_json::{Value, json};
use ubeeq_collection_release::plans::*;

const NOW: &str = "2026-01-01T12:00:00Z";
fn base() -> Value {
    create(&json!({
        "tenantId":"space","creatorId":"author","planId":"plan","actorId":"owner","now":NOW,
        "origin":"manual","kind":"ad_hoc","behaviour":"automatic","authorizationRevision":5,
        "latePolicy":{"mode":"hold","maximumLatenessMs":500}
    }))
    .unwrap()
}
#[test]
fn reservations_are_replayable_and_private_until_completed() {
    let plan = base();
    let reserved = reserve(&plan, 1, NOW, None).unwrap();
    assert!(
        logical_row(&reserved)
            .unwrap()
            .get("announcementId")
            .is_none()
    );
    assert_eq!(reserve(&reserved, 2, NOW, None).unwrap(), reserved);
    assert_eq!(
        reserve(&reserved, 2, NOW, Some("different"))
            .unwrap_err()
            .code,
        "GENERATION_CONFLICT"
    );
    assert!(complete(&plan, 1, "announcement:plan", NOW).is_err());
    assert!(complete(&reserved, 1, "announcement:plan", NOW).is_err());
    let active = complete(&reserved, 2, "announcement:plan", NOW).unwrap();
    assert_eq!(
        complete(&active, 3, "announcement:plan", NOW).unwrap(),
        active
    );
    assert_eq!(
        logical_row(&active).unwrap()["announcementId"],
        "announcement:plan"
    );
}
#[test]
fn vanished_content_needs_a_new_review() {
    let mut plan = base();
    plan["releaseId"] = json!("batch");
    let mut input = json!({"plan":plan,"expectedRevision":1,"now":NOW,"featureEnabled":true,"readiness":{"ready":true}});
    let ready = evaluate(&input).unwrap();
    assert_eq!(ready["releaseReadyAt"], NOW);
    input["plan"] = ready;
    input["expectedRevision"] = json!(2);
    input["readiness"] = json!({"ready":false});
    let held = evaluate(&input).unwrap();
    assert_eq!(held["gateState"], "held");
    assert_eq!(held["holds"][0]["code"], "SOURCE_CHANGED");
    input["plan"] = held;
    input["expectedRevision"] = json!(3);
    input["readiness"] = json!({"ready":true});
    assert_eq!(evaluate(&input).unwrap()["gateState"], "held");
    input["reviewedAuthorizationRevision"] = json!(5);
    assert_eq!(evaluate(&input).unwrap_err().code, "GENERATION_CONFLICT");
    input["reviewedAuthorizationRevision"] = json!(6);
    assert_eq!(evaluate(&input).unwrap()["gateState"], "ready_to_prepare");
}
#[test]
fn hold_identity_preserves_order_and_replaces_evidence() {
    let input = json!({"plan":base(),"expectedRevision":1,"now":NOW,"featureEnabled":true,
      "validationHolds":[{"code":"SOURCE_CHANGED","message":"A","evidence":1},{"code":"RULES_CHANGED","message":"B"},{"code":"SOURCE_CHANGED","message":"A","evidence":2}]});
    assert_eq!(
        evaluate(&input).unwrap()["holds"],
        json!([{"code":"SOURCE_CHANGED","message":"A","evidence":2},{"code":"RULES_CHANGED","message":"B"}])
    );
}
#[test]
fn unknown_effects_fence_replacement_and_old_generations_cannot_send() {
    let plan = complete(
        &reserve(&base(), 1, NOW, None).unwrap(),
        2,
        "announcement:plan",
        NOW,
    )
    .unwrap();
    let step = json!({"logicalStepId":"a","state":"pending","deliveryId":"old","contentRevision":"before","generation":1,"dueAt":NOW,"destinationKey":"target"});
    let mut edit = json!({"plan":plan,"expectedRevision":3,"expectedGeneration":1,"now":NOW,
        "steps":[step],"replacements":[{"logicalStepId":"a","deliveryId":"new","contentRevision":"after","dueAt":NOW}]});
    edit["steps"][0]["state"] = json!("needs_reconciliation");
    assert_eq!(replace_unsent(&edit).unwrap_err().code, "OUTCOME_UNKNOWN");
    edit["steps"][0]["state"] = json!("pending");
    let updated = replace_unsent(&edit).unwrap();
    assert_eq!(updated["plan"]["generation"], 2);
    assert_eq!(updated["superseded"][0]["state"], "cancelled");
    assert_eq!(updated["steps"][0]["supersedesDeliveryId"], "old");
    let mut check = json!({"plan":updated["plan"],"step":step,"expectedRevision":4,"expectedGeneration":2,"featureEnabled":true,"authorizationValid":true,"linksAvailable":true,"policyAllowed":true,"sourceAvailable":true,"now":NOW});
    assert_eq!(check_send(&check).unwrap_err().code, "GENERATION_CONFLICT");
    check["step"] = updated["steps"][0].clone();
    check_send(&check).unwrap();
    check["now"] = json!("2026-01-01T12:00:00.501Z");
    assert_eq!(check_send(&check).unwrap_err().code, "SCHEDULE_EXPIRED");
}
#[test]
fn missing_and_duplicate_destinations_cannot_count_as_delivered() {
    let a = json!({"logicalStepId":"a","state":"published"});
    assert_eq!(aggregate(&[], &[]), "failed");
    assert_eq!(aggregate(&["a", "b"], std::slice::from_ref(&a)), "failed");
    assert_eq!(aggregate(&["a"], &[a.clone(), a]), "failed");
}
#[test]
fn refuse_injected_authority_and_counter_overflow() {
    for key in ["materialization", "schedule", "releaseReadyAt"] {
        let mut plan = base();
        plan["now"] = json!(NOW);
        plan[key] = json!("unreviewed");
        assert!(create(&plan).is_err());
    }
    let mut plan = base();
    plan["revision"] = json!(9_007_199_254_740_991_u64);
    assert_eq!(
        reserve(&plan, 9_007_199_254_740_991, NOW, None)
            .unwrap_err()
            .code,
        "GENERATION_CONFLICT"
    );
}

#[test]
fn reject_malformed_schedules_and_require_positive_fresh_authority() {
    let mut input = json!({"plan":base(),"expectedRevision":1,"now":NOW,"featureEnabled":true});
    for value in [
        json!({}),
        json!({"state":"unknown"}),
        json!({"state":"held","holds":{}}),
    ] {
        input["schedule"] = value;
        assert_eq!(evaluate(&input).unwrap_err().code, "INVALID_INPUT");
    }
    let plan = complete(
        &reserve(&base(), 1, NOW, None).unwrap(),
        2,
        "announcement:plan",
        NOW,
    )
    .unwrap();
    let send = json!({"plan":plan,"step":{"generation":1,"state":"pending","dueAt":NOW},
        "expectedRevision":3,"expectedGeneration":1,"featureEnabled":true,"authorizationValid":true,
        "linksAvailable":true,"policyAllowed":true,"sourceAvailable":true,"now":NOW});
    for field in [
        "authorizationValid",
        "featureEnabled",
        "linksAvailable",
        "sourceAvailable",
        "policyAllowed",
    ] {
        let mut missing = send.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(check_send(&missing).is_err());
        missing[field] = json!("true");
        assert!(check_send(&missing).is_err());
    }
}
