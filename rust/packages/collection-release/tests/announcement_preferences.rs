use serde_json::{Value, json};
use ubeeq_collection_release::plans::preferences::{validate, validate_projection_source};

fn settings() -> Value {
    let disabled = json!({
        "behaviour":"off", "destinations":[],
        "template":{"blocks":[{"id":"body","type":"paragraph","text":"{{collection.title}}"}]},
        "media":{"mode":"none"}, "links":{"secondary":[]},
        "completion":{"mode":"all_required"},
        "timing":{"mode":"after_publication","timeZone":"UTC"},
        "latePolicy":{"mode":"hold","maximumLatenessMs":null}
    });
    json!({"schemaVersion":1,"initial":disabled,"additions":disabled})
}

fn source() -> Value {
    json!({
        "tenantId":"space","creatorId":"author","planId":"plan",
        "schemaVersion":1,"generation":3,"revision":7,"trigger":"initial",
        "destinationSteps":[], "effectivePreferences":{"settings":settings()}
    })
}

#[test]
fn projection_requires_scope_and_a_safe_next_revision() {
    let plan = source();
    let check = |p: &Value| validate_projection_source("space", "author", "plan", 7, p);
    check(&plan).unwrap();
    for (field, invalid) in [
        ("planId", json!("other")),
        ("creatorId", json!("other")),
        ("tenantId", json!("other")),
        ("schemaVersion", json!(2)),
        ("revision", json!(3)),
        ("generation", json!(0)),
        ("generation", json!(9_007_199_254_740_992_u64)),
        ("trigger", json!("ad_hoc")),
        ("destinationSteps", json!(vec![json!({}); 21])),
        ("effectivePreferences", Value::Null),
    ] {
        let mut changed = plan.clone();
        changed[field] = invalid;
        assert_eq!(
            check(&changed).unwrap_err().message,
            "Invalid plan identity, revision or destination scope.",
            "{field}"
        );
        changed.as_object_mut().unwrap().remove(field);
        assert!(check(&changed).is_err(), "{field}");
    }
    let mut additions = plan;
    additions["trigger"] = json!("additions");
    additions["destinationSteps"] = json!(vec![json!({}); 20]);
    check(&additions).unwrap();
    for revision in [0, 9_007_199_254_740_991_u64] {
        additions["revision"] = json!(revision);
        assert!(
            validate_projection_source("space", "author", "plan", revision, &additions).is_err()
        );
    }
}

#[test]
fn validate_both_triggers_even_if_they_are_disabled() {
    for field in ["initial", "additions"] {
        let mut plan = source();
        plan["effectivePreferences"]["settings"][field]["timing"]["timeZone"] =
            json!("Invalid/Zone");
        assert_eq!(
            validate_projection_source("space", "author", "plan", 7, &plan)
                .unwrap_err()
                .message,
            "Choose a valid IANA scheduling time zone."
        );
    }
}

#[test]
fn reject_unknown_template_variables_without_quoting_input() {
    for path in ["template", "media"] {
        let mut prefs = settings();
        let input = "{{private.example}}";
        if path == "template" {
            prefs["initial"]["template"]["blocks"][0]["text"] = json!(input);
        } else {
            prefs["initial"]["media"] = json!({"mode":"cover","altText":"alt","caption":input});
        }
        let err = validate(&prefs).unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");
        assert!(!err.message.contains("private"));
    }
}

#[test]
fn a_fold_requires_an_explicit_choice_and_the_matching_saved_instant() {
    let mut prefs = settings();
    prefs["initial"]["timing"] = json!({"mode":"at_time","civilTime":{
        "timeZone":"America/Winnipeg","localDateTime":"2025-11-02T01:15:00",
        "instant":"2025-11-02T07:15:00Z"
    }});
    let error = validate(&prefs).unwrap_err();
    assert_eq!(error.code, "REVIEW_REQUIRED", "{error}");
    prefs["initial"]["timing"]["civilTime"]["occurrence"] = json!("earlier");
    assert_eq!(validate(&prefs).unwrap_err().code, "INVALID_INPUT");
    prefs["initial"]["timing"]["civilTime"]["occurrence"] = json!("later");
    validate(&prefs).unwrap();
    prefs["initial"]["timing"]["civilTime"]["offsetMinutes"] = json!(-300);
    assert_eq!(validate(&prefs).unwrap_err().code, "INVALID_INPUT");
}
