//! JSON comparison driver for the original integration package.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_announcement_imports::{ExpectedPreview, Scope, Utc, require_preview};

fn verify(case: &Value) -> bool {
    if let Some(scope) = case.get("scope") {
        return Scope::validate(scope, &Utc).is_ok();
    }
    let expected = &case["expected"];
    let field = |key: &str| expected[key].as_str().unwrap_or_default();
    require_preview(
        &case["binding"],
        ExpectedPreview {
            tenant_id: field("tenantId"),
            owner_id: field("ownerId"),
            requested_by_user_id: field("requestedByUserId"),
            connection_id: field("connectionId"),
            authorization_revision: field("authorizationRevision"),
            selected_source_keys: &expected["selectedSourceKeys"],
            now_ms: expected["now"].as_i64().expect("fixture time"),
        },
        &Utc,
    )
    .is_ok()
}

fn main() {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&input).unwrap();
    println!("{}", json!(cases.iter().map(verify).collect::<Vec<_>>()));
}
