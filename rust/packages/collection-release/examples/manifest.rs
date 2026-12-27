//! Local, synthetic JSON comparison driver. No storage or transport.
use serde_json::{Value, json};
use std::io;
use ubeeq_collection_release::{manifest, plans::PlanError};

fn operation(request: &Value) -> Result<Value, PlanError> {
    if let Some(pieces) = request.get("chunks") {
        return manifest::read(
            request,
            &request["reference"],
            pieces.as_array().unwrap().clone(),
        )
        .map(Value::Array);
    }
    let document = manifest::prepare(request)?;
    let rows = manifest::read(
        request,
        &document["reference"],
        document["chunks"].as_array().unwrap().clone(),
    )?;
    assert_eq!(Value::Array(rows), request["requirements"]);
    Ok(document)
}
fn main() {
    let input: Vec<Value> = serde_json::from_reader(io::stdin()).unwrap();
    let results = input
        .iter()
        .map(|request| {
            operation(request).unwrap_or_else(|e| json!({"code":e.code,"message":e.message}))
        })
        .collect::<Vec<_>>();
    serde_json::to_writer(io::stdout(), &results).unwrap();
}
