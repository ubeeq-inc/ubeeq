use serde_json::{Value, json};
use ubeeq_publication_reconciliation::*;

#[test]
fn grouping_preserves_multiplicity_nested_keys_and_unicode() {
    let a = json!({"words":[{"b":1,"a":["Ω","é","a"]},false,{}],"indices":{"10":1,"-1":3,"2":2}});
    let b = json!({"indices":{"-1":3,"2":2,"10":1},"words":[{},{"a":["a","Ω","é"],"b":1},false]});
    assert!(equivalent(Some(&a), Some(&b)).unwrap());
    assert!(
        stable_json(&a)
            .unwrap()
            .contains(r#"{"2":2,"10":1,"-1":3}"#)
    );
    assert!(!equivalent(Some(&json!([1])), Some(&json!([1, 1]))).unwrap());
    assert_eq!(stable_json(&json!([1.0, 1e-7])).unwrap(), "[1,1e-7]");
}

#[test]
fn absence_is_distinct_from_null_and_diagnostics_keep_the_source_order() {
    let fields = diff(&json!({"a":null}), &json!({"b":null}), &json!({"a":[2,1]})).unwrap();
    assert_eq!(
        fields[0],
        json!({"field":"a","lastSynced":null,"remote":[2,1],"localChanged":true,"remoteChanged":true,"conflict":true})
    );
    assert!(fields[1].get("lastSynced").is_none());
    assert_eq!(status(&fields).unwrap(), "conflict");
    assert!(!equivalent(None, Some(&Value::Null)).unwrap());
}

#[test]
fn baseline_moves_only_when_in_sync() {
    let original = json!({"name":"previous"});
    let mut a = json!({"name":"current"});
    let b = json!({"name":"current","place":1});
    let first = observe(None, &a, &b, "one").unwrap();
    assert_eq!(first["baseline"], b);
    assert_eq!(first["status"], "local_newer");
    let next = observe(Some(&original), &a, &b, "two").unwrap();
    assert_eq!(next["status"], "non_conflicting_changes");
    assert_eq!(next["baseline"], original);
    a["name"] = json!("later");
    assert_eq!(next["fields"][0]["local"], "current");
    let same = observe(
        Some(&json!({"a":[2,1]})),
        &json!({"a":[1,2]}),
        &json!({"a":[1,2]}),
        "three",
    )
    .unwrap();
    assert_eq!(same["baseline"]["a"], json!([1, 2]));
    assert_eq!(same["status"], "in_sync");
    assert_eq!(status(&diff(&a, &a, &b).unwrap()).unwrap(), "remote_newer");
}

#[test]
fn every_resolution_is_explicit_and_detachment_only_drops_requested_top_level_keys() {
    let ours = json!({"original":true});
    let mut theirs = json!({"id":1,"nested":{"id":2}});
    for action in [
        "accept_remote",
        "keep_local",
        "create_detached_copy",
        "unknown",
    ] {
        assert_eq!(
            resolve(&ours, &theirs, action, false, &[]),
            Err(Error::ConfirmationRequired)
        );
    }
    assert_eq!(
        resolve(&ours, &theirs, "unknown", true, &[]),
        Err(Error::UnsupportedAction)
    );
    let plan = resolve(&ours, &theirs, "create_detached_copy", true, &["id"]).unwrap();
    assert_eq!(theirs["id"], 1);
    theirs["nested"]["id"] = json!(9);
    assert_eq!(
        plan,
        json!({"local":ours,"detachedCopy":{"nested":{"id":2}}})
    );
}

#[test]
fn rejects_non_objects_incomplete_diffs_and_excessive_depth() {
    assert_eq!(
        diff(&Value::Null, &json!({}), &json!({})),
        Err(Error::InvalidSnapshot)
    );
    assert_eq!(
        status(&[json!({"conflict":false})]),
        Err(Error::InvalidSnapshot)
    );
    let mut item = Value::Null;
    for _ in 0..129 {
        item = Value::Array(vec![item])
    }
    assert_eq!(stable_json(&item), Err(Error::InvalidSnapshot));
}
