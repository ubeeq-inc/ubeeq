use serde_json::json;
use ubeeq_runtime_contracts::identity::fingerprint as hash;
#[test]
fn original_javascript_number_and_property_enumeration_contract() {
    assert_eq!(
        hash(&json!({"b":1,"a":2})),
        "d3626ac30a87e6f7a6428233b3c68299976865fa5508e4267c5415c76af7a772"
    );
    assert_eq!(
        hash(&json!({"10":"ten","2":"two","🙂":-0.0,"\u{e000}":1.2190687403296039})),
        "192ee0ed08dcfc6089ba5b6a2ac0474587c8c0b048b691e11d938ffc67b14fb9"
    );
    assert_eq!(
        hash(&json!([1e-7, 1e21, 9007199254740993u64, 1e-6])),
        "9d0f9f7350abd25b9822db23e0d405c4a338e4dc4cd208bf763f4d7eb3050bc6"
    );
}

#[test]
fn compact_utf8_bytes_include_escapes_and_ecmascript_number_spelling() {
    let row = json!({"s":"🍂\n\"","n":[1.0, -0.0, 1e-6, 1e21]});
    let wire = r#"{"s":"🍂\n\"","n":[1,0,0.000001,1e+21]}"#;
    assert_eq!(
        ubeeq_runtime_contracts::identity::encoded_len(&row),
        wire.len()
    );
}
