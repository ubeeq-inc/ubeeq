//! Local differential driver. Each input includes the evaluation time.
use serde_json::{Value, json};
use ubeeq_collection_release::{InvalidInput, evaluate, instant};

fn response(input: &Value) -> Result<Value, InvalidInput> {
    let required = |field: &str| input[field].as_str().ok_or(InvalidInput);
    let links = match input.get("links") {
        Some(links) if !links.is_null() => links.as_array().ok_or(InvalidInput)?.as_slice(),
        _ => &[],
    };
    Ok(evaluate(
        required("releaseId")?,
        input["requirements"].as_array().ok_or(InvalidInput)?,
        input["observations"].as_array().ok_or(InvalidInput)?,
        &input["rule"],
        links,
        instant(required("now")?).ok_or(InvalidInput)?,
    )?
    .to_json())
}

fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let output: Vec<Value> = cases
        .iter()
        .map(|input| match response(input) {
            Ok(value) => json!({"output":value}),
            Err(InvalidInput) => json!({"error":"INVALID_INPUT"}),
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &output).unwrap();
}
