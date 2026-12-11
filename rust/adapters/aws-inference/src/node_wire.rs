//! Compatibility with the retained official JavaScript SDK's binary-field
//! decoding. These are public AWS Converse response field paths, not an
//! application proposal schema. The host separately validates its own policy.
use serde_json::Value;
use std::sync::LazyLock;

static PATHS: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(include_str!("node-binary-paths.json"))
        .expect("The committed public SDK field inventory is valid JSON");
    serde_json::from_value(schema["paths"].clone())
        .expect("The committed public SDK field inventory contains string paths")
});
fn base64(value: &str) -> bool {
    let core = value.trim_end_matches('=');
    value.len().is_multiple_of(4)
        && value.len() - core.len() <= 2
        && core
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}
fn valid(value: &Value, path: &[String]) -> bool {
    let Some((head, tail)) = path.split_first() else {
        return value.as_str().is_none_or(base64);
    };
    match head.as_str() {
        "$list" => value
            .as_array()
            .is_none_or(|v| v.iter().all(|v| valid(v, tail))),
        "$map" => match value {
            Value::Object(v) => v.values().all(|v| valid(v, tail)),
            Value::Array(v) => v.iter().all(|v| valid(v, tail)),
            _ => true,
        },
        field => value.get(field).is_none_or(|v| valid(v, tail)),
    }
}
/// The retained Node SDK decodes all declared binary fields before returning a
/// response, even fields the application does not use. Invalid base64 therefore
/// cannot become a known successful application result. Non-string field values
/// retain the original decoder's permissive behavior. This does not validate a
/// model's tool schema, normalize its output, or turn a failed Rust SDK decode
/// into a successful generated SDK output.
pub fn binary_fields_valid(value: &Value) -> bool {
    PATHS.iter().all(|p| valid(value, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn unused_declared_binary_fields_still_obey_the_original_sdk_boundary() {
        for bytes in [
            json!("!invalid!"),
            json!("A"),
            json!("AA=="),
            json!(""),
            json!(0),
            Value::Null,
        ] {
            let valid = bytes.as_str().is_none_or(|v| matches!(v, "AA==" | ""));
            assert_eq!(
                binary_fields_valid(
                    &json!({"output":{"message":{"content":[{"image":{"source":{"bytes":bytes}}}]}}})
                ),
                valid
            );
            assert_eq!(
                binary_fields_valid(
                    &json!({"output":{"message":{"content":[{"reasoningContent":{"redactedContent":bytes}}]}}})
                ),
                valid
            );
            // Arbitrary JSON tool input is document data, not an SDK blob.
            assert!(binary_fields_valid(
                &json!({"output":{"message":{"content":[{"toolUse":{"input":{"source":{"bytes":bytes}}}}]}}})
            ));
        }
    }
}
