//! Local oracle driver for collection mapping decisions.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_creator_collections::Scope;

fn main() {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&buf).unwrap();
    let scope = Scope::authorize("tenant", "creator", true).unwrap();
    let replies: Vec<_> = cases
        .iter()
        .map(|case| {
            let existing: Vec<_> = case["competing"].as_array().unwrap().iter().collect();
            let members: Vec<_> = case["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            match scope.validate_mapping(&case["mapping"], &existing, &members) {
                Ok(()) => Value::Null,
                Err(e) => json!({"code":e.code(),"message":e.message()}),
            }
        })
        .collect();
    println!("{}", json!(replies));
}
