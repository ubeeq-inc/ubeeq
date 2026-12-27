//! Synthetic JSON comparisons only. Each line is an independent case.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_publication_reconciliation::{Result, diff, observe, resolve, stable_json, status};

fn compare(input: &Value) -> Result<Value> {
    let prev = input.get("previous");
    let local = &input["local"];
    let remote = &input["remote"];
    let changes = diff(prev.unwrap_or(remote), local, remote)?;
    let exclude = input["exclude"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key.as_str().unwrap())
        .collect::<Vec<_>>();
    let resolution = resolve(
        local,
        remote,
        input["action"].as_str().unwrap(),
        input["confirmed"] == true,
        &exclude,
    )
    .unwrap_or_else(|e| json!({"error":e.message()}));
    Ok(json!({
       "local":stable_json(local)?,
       "remote":stable_json(remote)?,
       "status":status(&changes)?,
       "fields":changes,
       "observation":observe(prev,local,remote,"t")?,
       "proposal":resolution
    }))
}

fn main() {
    for line in io::stdin().lock().lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        println!("{}", compare(&row).unwrap());
    }
}
