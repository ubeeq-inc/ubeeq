use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_customer_scope_claims::scope::{Realm, apply};
fn invoke(case: &Value) -> Result<Value, &'static str> {
    let config = &case["configuration"];
    let clients = config["clientIds"]
        .as_array()
        .ok_or("configuration")?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or("configuration"))
        .collect::<Result<Vec<_>, _>>()?;
    let realm = Realm::new(
        config["userPoolId"]
            .as_str()
            .ok_or("configuration")?
            .to_owned(),
        clients,
    )?;
    let original = &case["event"];
    realm.validate_event(original)?;
    if case["delegateError"] == true {
        return Err("delegate");
    }
    apply(original, case.get("delegated").unwrap_or(original).clone())
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let cases: Vec<Value> = serde_json::from_str(&input)?;
    let results: Vec<Value> = cases
        .iter()
        .map(|case| match invoke(case) {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(_) => json!({"ok":false}),
        })
        .collect();
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}
