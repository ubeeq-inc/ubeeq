use serde_json::{Value, json};
use std::io::{self, Read};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    let input: Vec<Value> = serde_json::from_str(&text)?;
    let result: Vec<_> = input
        .iter()
        .map(|c| {
            match ubeeq_ecmascript_date::parse_json(
                c.get("value"),
                &ubeeq_ecmascript_date::SystemLocalTime,
            ) {
                Ok(value) => json!({"value":value}),
                Err(error) => json!({"error":error.to_string()}),
            }
        })
        .collect();
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
