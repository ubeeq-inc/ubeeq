//! Canonical plain JSON identities with ECMAScript number formatting,
//! UTF-16 key ordering and JSON array-index property enumeration.
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The exact UTF-8 serialization used to count and identify persisted
/// JSON documents. Inputs must use ECMAScript-representable numbers.
pub fn canonical_json(value: &Value) -> String {
    let mut text = String::new();
    canonical(value, &mut text);
    text
}

pub fn fingerprint(value: &Value) -> String {
    Sha256::digest(canonical_json(value).as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn index(key: &str) -> Option<u32> {
    let n = key.parse::<u32>().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}
fn canonical(value: &Value, text: &mut String) {
    match value {
        Value::Null => text.push_str("null"),
        Value::Bool(v) => text.push_str(if *v { "true" } else { "false" }),
        Value::Number(n) => {
            text.push_str(ryu_js::Buffer::new().format(n.as_f64().expect("finite JSON number")))
        }
        Value::String(s) => text.push_str(&serde_json::to_string(s).expect("JSON string")),
        Value::Array(values) => {
            text.push('[');
            for (i, v) in values.iter().enumerate() {
                if i != 0 {
                    text.push(',');
                }
                canonical(v, text);
            }
            text.push(']');
        }
        Value::Object(values) => {
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort_by(|a, b| match (index(a), index(b)) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.encode_utf16().cmp(b.encode_utf16()),
            });
            text.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i != 0 {
                    text.push(',');
                }
                text.push_str(&serde_json::to_string(k).expect("JSON key"));
                text.push(':');
                canonical(&values[k], text);
            }
            text.push('}');
        }
    }
}

#[test]
fn identity_encoding_preserves_ecmascript_bytes() {
    let v = serde_json::json!({"b":"é","10":1e20,"2":-0.0,"a":1e-7,"z":true});
    assert_eq!(
        canonical_json(&v),
        r#"{"2":0,"10":100000000000000000000,"a":1e-7,"b":"é","z":true}"#
    );
}
