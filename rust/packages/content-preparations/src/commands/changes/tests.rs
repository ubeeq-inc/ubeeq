use super::*;

#[test]
fn review_is_single_revision_and_expires_at_the_boundary() {
    let mut draft = json!({"id":"id","revision":4,"changes":{}});
    let digest = fingerprint(&draft);
    draft["review"] = json!({"id":"r","workflowRevision":4,"fingerprint":digest,"blockers":[],"expiresAt":"2026-11-14T00:05:00Z"});
    for at in ["2026-11-14T00:05:00Z", "2026-11-14T00:05:00.001Z"] {
        assert_eq!(
            reviewed(&mut draft.clone(), "r", &digest, at)
                .unwrap_err()
                .code,
            "review_stale"
        );
    }
    draft["title"] = json!("changed");
    assert_eq!(
        reviewed(&mut draft, "r", &digest, "2026-11-14T00:00:00Z")
            .unwrap_err()
            .code,
        "review_stale"
    );
}
#[test]
fn volume_graph_requires_a_complete_acyclic_active_parent_set() {
    let mut graph = HashMap::new();
    for i in 0..4000 {
        let parents = if i == 0 {
            json!([])
        } else {
            json!([format!("v{}", i - 1)])
        };
        graph.insert(
            format!("v{i}"),
            json!({"type":"volume","volumeIds":parents}),
        );
    }
    assert!(collection::validate(&graph).is_ok());
    graph.get_mut("v0").unwrap()["volumeIds"] = json!(["v3999"]);
    assert_eq!(
        collection::validate(&graph).unwrap_err().code,
        "hierarchy_cycle"
    );
    graph.get_mut("v0").unwrap()["volumeIds"] = json!(["missing"]);
    assert!(collection::validate(&graph).is_err());
}
#[test]
fn order_rejects_duplicate_or_unbounded_references() {
    assert!(order(&json!(["x", "x"])).is_err());
    assert!(order(&json!(["a/b"])).is_err());
    let values = (0..251).map(|i| i.to_string()).collect::<Vec<_>>();
    assert!(order(&json!(values)).is_err());
}
