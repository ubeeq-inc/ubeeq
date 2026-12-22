use serde_json::{Value, json};
use ubeeq_aws_collection_metadata::*;
use ubeeq_collection_metadata::{Result, empty_graph, empty_state, service::Plan};

fn partition() -> Partition<'static> {
    Partition::new("t", "c", "cell", "album").unwrap()
}
fn initial() -> Plan {
    let mut state = empty_state();
    state["revision"] = json!(1);
    state["initialized"] = json!(true);
    for group in [
        "connections",
        "snapshots",
        "proposals",
        "provenance",
        "audit",
        "executions",
        "commands",
    ] {
        state[group] = json!([{"id":"1","note":"original"}])
    }
    Plan {
        state,
        graph: Some(json!({"revision":1,"routes":[]})),
        expected_graph_revision: Some(0),
        collection: None,
        result_id: None,
        authorization_actors: ["user".to_owned()].into(),
    }
}
fn rows() -> Vec<Value> {
    partition()
        .writes(&empty_state(), 0, 0, &initial())
        .unwrap()
        .into_iter()
        .filter(|w| w.item["PK"] != GRAPH_PK)
        .map(|w| w.item)
        .collect()
}
fn failure<T>(r: Result<T>, code: &str) {
    let e = r.err().expect("expected error");
    assert_eq!(e.code, code, "{}", e.message)
}

#[test]
fn roundtrip_preserves_the_order_of_the_scoped_query_and_unknown_header_fields() {
    let p = partition();
    assert_eq!(p.key(), "TENANT#t#COLLECTION_METADATA#album");
    assert_eq!(p.load(&[]).unwrap(), empty_state());
    let mut input = rows();
    assert_eq!(p.load(&input).unwrap(), initial().state);
    input[0]["header"]["extension"] = json!({"tag":17});
    input.push(json!({"PK":p.key(),"SK":"commands#z#12","group":"commands","value":{"id":"z#12"}}));
    input.push(json!({"PK":p.key(),"SK":"commands#0","group":"commands","value":{"id":"0"}}));
    input.reverse();
    let got = p.load(&input).unwrap();
    assert_eq!(got["extension"]["tag"], 17);
    assert_eq!(
        got["commands"],
        json!([{"id":"0"},{"id":"1","note":"original"},{"id":"z#12"}])
    );
}
#[test]
fn mismatched_old_or_incomplete_rows_are_never_exposed() {
    let p = partition();
    let data = rows();
    failure(p.load(&data[1..]), "stale_revision");
    for (n, k, v, code) in [
        (0, "PK", json!("other"), "permission_denied"),
        (0, "creatorId", json!("other"), "permission_denied"),
        (0, "cellId", json!("other"), "permission_denied"),
        (0, "revision", json!(2), "stale_revision"),
        (1, "group", json!("commands"), "stale_revision"),
        (1, "SK", json!("connections#2"), "stale_revision"),
        (
            1,
            "value",
            json!({"id":"1","tenantId":"other"}),
            "permission_denied",
        ),
    ] {
        let mut bad = data.clone();
        bad[n][k] = v;
        failure(p.load(&bad), code)
    }
    let mut bad = data.clone();
    bad.push(data[1].clone());
    failure(p.load(&bad), "stale_revision");
    let mut bad = data.clone();
    bad[0]["header"]["commands"] = json!([]);
    failure(p.load(&bad), "stale_revision");
    failure(
        Partition::new("t#COLLECTION_METADATA#x", "c", "region", "album"),
        "permission_denied",
    );
}
#[test]
fn append_only_histories_and_detached_connections_keep_their_keys() {
    let p = partition();
    let before = initial().state;
    for group in ["snapshots", "provenance", "audit", "executions", "commands"] {
        let mut changed = initial();
        changed.state["revision"] = json!(2);
        changed.state[group][0]["note"] = json!("tamper");
        failure(p.writes(&before, 1, 0, &changed), "invalid_request");
        changed.state[group] = json!([]);
        failure(p.writes(&before, 1, 0, &changed), "invalid_request");
        changed.state[group] = json!([{"id":"1","note":"original"},{"id":"1","note":"original"}]);
        failure(p.writes(&before, 1, 0, &changed), "stale_revision");
    }
    let mut changed = initial();
    changed.state["revision"] = json!(2);
    changed.state["proposals"] = json!([]);
    failure(p.writes(&before, 1, 0, &changed), "invalid_request");
}
#[test]
fn replacement_plan_contains_only_changes_and_old_values() {
    let p = partition();
    let before = initial().state;
    assert!(
        p.writes(&empty_state(), 0, 0, &initial())
            .unwrap()
            .iter()
            .all(|w| w.guard == Guard::Absent)
    );
    let mut edit = initial();
    edit.state["revision"] = json!(2);
    edit.state["connections"][0]["lifecycle"] = json!("DETACHED");
    edit.state["commands"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"new"}));
    edit.graph = Some(json!({"revision":4,"routes":[]}));
    edit.expected_graph_revision = Some(3);
    let changes = p.writes(&before, 1, 0, &edit).unwrap();
    assert_eq!(changes.len(), 4);
    assert_eq!(
        changes[0].guard,
        Guard::Header {
            revision: 1,
            creator: "c".into()
        }
    );
    assert_eq!(
        changes[1].guard,
        Guard::Previous(before["connections"][0].clone())
    );
    assert_eq!(changes[2].guard, Guard::Absent);
    assert_eq!(changes[3].guard, Guard::Graph { revision: 3 });
    assert_eq!(changes[3].item["PK"], GRAPH_PK);
    assert_eq!(
        graph(Some(&changes[3].item)).unwrap(),
        edit.graph.clone().unwrap()
    );
    assert_eq!(graph(None).unwrap(), empty_graph());
    failure(graph(Some(&changes[0].item)), "stale_revision");
    failure(p.writes(&before, 2, 0, &edit), "stale_revision");
    edit.expected_graph_revision = Some(2);
    failure(p.writes(&before, 1, 0, &edit), "stale_revision");
    edit.expected_graph_revision = Some(3);
    edit.collection =
        Some(json!({"tenantId":"t","creatorId":"c","collectionId":"another","revision":1}));
    failure(p.writes(&before, 1, 0, &edit), "permission_denied");
}
#[test]
fn enforce_total_count_and_utf8_size_on_actual_items_including_header() {
    check_budget(100).unwrap();
    failure(check_budget(101), "storage_budget");
    let p = partition();
    let mut plan = initial();
    plan.state["commands"] = json!(
        (0..92)
            .map(|i| json!({"id":i.to_string()}))
            .collect::<Vec<_>>()
    );
    assert_eq!(p.writes(&empty_state(), 0, 0, &plan).unwrap().len(), 100);
    plan.state["commands"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"extra"}));
    failure(p.writes(&empty_state(), 0, 0, &plan), "storage_budget");
    let oversize = json!("🦀".repeat(87_500));
    let mut too_big = initial();
    too_big.state["published"]["p"] = oversize.clone();
    failure(p.writes(&empty_state(), 0, 0, &too_big), "storage_budget");
    let mut too_big = initial();
    too_big.state["snapshots"][0]["text"] = oversize.clone();
    failure(p.writes(&empty_state(), 0, 0, &too_big), "storage_budget");
    let mut too_big = initial();
    too_big.graph.as_mut().unwrap()["routes"] = json!([oversize]);
    failure(p.writes(&empty_state(), 0, 0, &too_big), "storage_budget");
}
