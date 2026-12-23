//! Test-only JSON driver for checking the public core contract.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_publication_images as images;

fn watermark(value: &Value) -> Result<Value, images::Error> {
    let text = value["text"]
        .as_str()
        .filter(|s| s.encode_utf16().count() <= 100)
        .ok_or(images::Error::InvalidSelection)?;
    Ok(json!({"text":text}))
}

fn check(case: &Value) -> Result<Value, images::Error> {
    let v = &case["value"];
    match case["action"].as_str() {
        Some("resolve") => images::resolve(v, &watermark),
        Some("compare") => images::compare(v),
        Some("validate") => images::validate_selection(v, &watermark),
        Some("canonical") => {
            Ok(json!({"json":images::canonical_json(v)?,"digest":images::fingerprint(v)?}))
        }
        Some("identifier") => Ok(json!(images::is_identifier(v))),
        Some("revision") => Ok(json!(images::configuration_revision(v)?)),
        Some("delivery") => images::validate_delivery(v).map(|()| json!(true)),
        Some("review") => images::validate_review(v).map(|()| json!(true)),
        _ => Err(images::Error::InvalidJson),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let reader = io::stdin().lock().take(4 * 1024 * 1024);
    let cases: Vec<Value> = serde_json::from_reader(reader)?;
    let results: Vec<_> = cases
        .iter()
        .map(|case| match check(case) {
            Ok(value) => json!({"value":value}),
            Err(error) => json!({"error":error.code(),"message":error.to_string()}),
        })
        .collect();
    serde_json::to_writer(io::stdout().lock(), &results)?;
    Ok(())
}
