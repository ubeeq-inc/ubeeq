//! Compare a single in-memory command before any receipt or commit.
use serde_json::{Value, json};
use ubeeq_collection_metadata::service::*;
mod support;
use support::Fixture;

fn compare(input: Value) -> Value {
    let mut host = Fixture {
        config: &input["host"],
        sequence: 0,
        reads: 0,
    };
    let result = execute(
        &mut host,
        &input["collection"],
        &input["state"],
        &input["graph"],
        input["actor"].as_str().unwrap(),
        input["operation"].as_str().unwrap(),
        &input["body"],
    );
    match result {
        Ok(plan) => json!({"state":plan.state,"collection":plan.collection,"graph":plan.graph,
            "expectedGraphRevision":plan.expected_graph_revision,"resultId":plan.result_id,
            "actors":plan.authorization_actors,"reads":host.reads}),
        Err(e) => json!({"failure":e.to_json(),"reads":host.reads}),
    }
}
fn main() {
    let inputs: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let out: Vec<_> = inputs.into_iter().map(compare).collect();
    serde_json::to_writer(std::io::stdout().lock(), &out).unwrap();
}
