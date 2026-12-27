use serde_json::{Value, json};
use ubeeq_historical_announcements::{SnapshotError::*, validate_snapshot};

fn sample() -> Value {
    json!({
        "blocks":[{"kind":"text","text":"A🎨B","formatting":[{"type":"bold","start":1,"end":3}]},{"kind":"attachment","attachmentId":"picture"}],
        "attachments":[{"id":"picture","position":0,"kind":"source_attachment","mediaType":"image","archive":"archived","managedAssetId":"asset"}],
        "tags":[],"layout":[{"kind":"rows","blockIndexes":[0,1]}],"links":[]
    })
}

#[test]
fn code_points_and_code_units_are_distinct() {
    let mut v = sample();
    assert_eq!(validate_snapshot(&v), Ok(()));
    v["blocks"][0]["formatting"][0]["end"] = json!(4);
    assert_eq!(validate_snapshot(&v), Err(Block));
    v["blocks"][0]["text"] = json!("🎨".repeat(50_000));
    assert_eq!(validate_snapshot(&v), Ok(()));
    v["blocks"][0]["text"] = json!("🎨".repeat(50_001));
    assert_eq!(validate_snapshot(&v), Err(Block));
}

#[test]
fn attachment_ids_positions_and_indices_are_not_interchangeable() {
    let mut v = sample();
    let mut duplicate = v["attachments"][0].clone();
    duplicate["position"] = json!(1);
    v["attachments"].as_array_mut().unwrap().push(duplicate);
    assert_eq!(validate_snapshot(&v), Err(Attachment));
    v["attachments"][1]["id"] = json!("copy");
    v["attachments"][1]["position"] = json!(0);
    assert_eq!(validate_snapshot(&v), Err(Attachment));
    v["attachments"][1]["position"] = json!(1.0);
    assert_eq!(validate_snapshot(&v), Ok(()));
    v["attachments"][1]["archive"] = json!("excluded");
    assert_eq!(validate_snapshot(&v), Err(Attachment));
    v["attachments"].as_array_mut().unwrap().pop();
    v["blocks"][1]["attachmentId"] = json!("copy");
    assert_eq!(validate_snapshot(&v), Err(Block));
    v["blocks"].as_array_mut().unwrap().pop();
    assert_eq!(validate_snapshot(&v), Err(Layout));
}

#[test]
fn navigation_is_public_and_attachment_urls_are_unsigned() {
    let mut v = sample();
    v["links"] = json!([
        "https://example.invalid/page?q=one#part",
        "mailto:a@example.invalid",
        "tel:+123"
    ]);
    assert_eq!(validate_snapshot(&v), Ok(()));
    for bad in [
        "https://example.invalid/?amp;Token=one",
        "https://example.invalid/?%63ode=x",
        "https://example.invalid/#%74oken%3Dsample",
        "https://example.invalid/#x%1",
        "https://example.invalid/?to=https%3A%2F%2Fexample.invalid%2F%3Fauth%3Dx",
        "https://cdn.discordapp.net/path?ex=one",
        "mailto:a@example.invalid?subject=%0ax",
        "tel:bad",
    ] {
        v["links"] = json!([bad]);
        assert_eq!(validate_snapshot(&v), Err(Layout));
    }
    v["links"] = json!([]);
    v["attachments"][0]["sourceUrl"] = json!("https://example.invalid/asset?x=1");
    assert_eq!(validate_snapshot(&v), Err(Attachment));
    v["attachments"][0]["sourceUrl"] = json!("https://example.invalid/asset");
    assert_eq!(validate_snapshot(&v), Ok(()));
}

#[test]
fn retained_source_requires_the_sanitized_serialization() {
    let mut v = sample();
    v["sourceData"] = json!({"format":"discord","json":"{\"1\":true,\"name\":\"hello 🎨\",\"n\":1e-7}","truncated":false});
    assert_eq!(validate_snapshot(&v), Ok(()));
    for bad in [
        r#"{"id":"1","id":"1"}"#,
        r#"{"title": "a"}"#,
        r#"{"name":"ok","1":true}"#,
        r#"{"token":"placeholder"}"#,
        r#"{"nested":{"constructor":"hidden"}}"#,
        r#"{"video":["https://example.invalid/a?x=1"]}"#,
        r#"{"a":"see https://example.invalid/?sig=test."}"#,
    ] {
        v["sourceData"]["json"] = json!(bad);
        assert_eq!(validate_snapshot(&v), Err(UnsafeSource));
    }
    v["sourceData"]["json"] = json!("{");
    assert_eq!(validate_snapshot(&v), Err(SourceJson));
    v["sourceData"]["format"] = json!("other");
    assert_eq!(validate_snapshot(&v), Err(SourceData));
}

#[test]
fn serialized_limit_includes_json_escape_bytes() {
    let mut v = sample();
    let mut blocks = vec![json!({"kind":"text","text":"\n".repeat(100_000)}); 10];
    blocks.push(json!({"kind":"text","text":""}));
    v["blocks"] = json!(blocks);
    let free = 2_097_152 - serde_json::to_vec(&v).unwrap().len();
    v["blocks"][10]["text"] = json!("x".repeat(free));
    assert_eq!(validate_snapshot(&v), Ok(()));
    v["blocks"][10]["text"] = json!("x".repeat(free + 1));
    assert_eq!(validate_snapshot(&v), Err(InvalidSnapshot));
}
