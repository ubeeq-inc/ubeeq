//! Local differential test driver for the portable collection comparison.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_creator_collections::{Scope, plan::Comparison};

fn main() {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&buf).unwrap();
    let scope = Scope::authorize("t", "c", true).unwrap();
    let replies: Vec<_> = cases
        .iter()
        .map(|case| {
            scope
                .plan_destination(Comparison {
                    id: case["id"].as_str().unwrap(),
                    mapping: &case["mapping"],
                    inputs: &case["inputs"],
                    capabilities: &case["capabilities"],
                    observation: &case["observation"],
                    members: case["members"].as_array().unwrap(),
                    now: case["now"].as_str().unwrap(),
                })
                .unwrap_or_else(|error| json!({"code":error.code(),"message":error.message()}))
        })
        .collect();
    println!("{}", json!(replies));
}
