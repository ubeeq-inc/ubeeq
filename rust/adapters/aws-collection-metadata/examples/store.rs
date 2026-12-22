//! Local wire fixture. Plans are synthetic, with no table client.
use serde_json::{Value, json};
use ubeeq_aws_collection_metadata::*;
use ubeeq_collection_metadata::{Result, service::Plan};

fn compare(case: &Value) -> Result<Value> {
    let p = Partition::new("tenant", "creator", "home", "collection")?;
    let before = p.load(case["rows"].as_array().unwrap())?;
    let graph = graph(case.get("graph"))?;
    let input = &case["input"];
    let plan = Plan {
        state: input["state"].clone(),
        graph: input.get("graph").cloned(),
        collection: input.get("collection").cloned(),
        expected_graph_revision: input["expectedGraphRevision"].as_u64(),
        authorization_actors: ["editor".into()].into(),
        result_id: None,
    };
    let writes = p.writes(
        &before,
        input["expectedRevision"].as_u64().unwrap(),
        input["expectedCollectionRevision"]
            .as_u64()
            .unwrap_or_default(),
        &plan,
    )?;
    let items = writes.into_iter().map(|w| w.item).collect::<Vec<_>>();
    Ok(json!({"before":before,"graph":graph,"items":items}))
}
fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let out = cases
        .iter()
        .map(|c| compare(c).unwrap_or_else(|e| e.to_json()))
        .collect::<Vec<_>>();
    serde_json::to_writer(std::io::stdout().lock(), &out).unwrap();
}
