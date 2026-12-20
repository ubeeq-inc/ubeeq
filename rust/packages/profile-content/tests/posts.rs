use serde_json::{Value, json};
use ubeeq_profile_content::posts::{
    ContentBlockInputError, parse_authored_post_blocks, parse_stored_post_blocks,
    parse_stored_post_media_references, text_prefix,
};

#[test]
fn preserves_positions_and_prefers_stored_names() {
    let rows = json!([0, {"type":"unknown"}, {"type":" section ", "children":[
        {"type":"image","mediaId":" retained ","assetId":"shadow","id":" other "},
        {"type":"heading","level":6.1,"blocks":[],"data":{"z":true}}]}]);
    assert_eq!(
        parse_stored_post_blocks(&rows).unwrap(),
        [json!({
        "type":"section", "blockId":"section-3","blocks":[
            {"type":"image","blockId":"other","mediaId":"retained"},
            {"type":"heading","level":6,"blocks":[],"payload":{"z":true},"blockId":"section-3/heading-2"}
        ]})]
    );
}

#[test]
fn budgets_include_unknown_rows_and_opaque_metadata() {
    let mut value = json!(true);
    for _ in 0..64 {
        value = Value::Array(vec![value]);
    }
    assert!(parse_stored_post_blocks(&value).is_ok());
    assert_eq!(
        parse_authored_post_blocks(&json!({"unknown":value})),
        Err(ContentBlockInputError::Nesting)
    );
    assert_eq!(
        parse_authored_post_blocks(&Value::Array(vec![Value::Null; 10_000])),
        Err(ContentBlockInputError::NodeBudget)
    );
    assert_eq!(
        parse_stored_post_blocks(&json!({"unknown":value})),
        Err(ContentBlockInputError::Nesting)
    );
    assert!(parse_stored_post_blocks(&Value::Array(vec![Value::Null; 9_999])).is_ok());
    assert_eq!(
        parse_stored_post_blocks(&json!([{"type":"unknown","data":vec![false;9_997]}])),
        Err(ContentBlockInputError::NodeBudget)
    );
}

#[test]
fn bounds_generated_id_amplification() {
    let rows = json!([{"type":"section","id":"a".repeat(4096),"children":vec![json!({"type":"quote"});2600]}]);
    assert_eq!(
        parse_authored_post_blocks(&rows),
        Err(ContentBlockInputError::ExpandedIds)
    );
    assert_eq!(
        parse_stored_post_blocks(&rows),
        Err(ContentBlockInputError::ExpandedIds)
    );
}

#[test]
fn distinguishes_absent_null_and_explicit_false() {
    let rows = json!([{"assetId":"x","discoverable":false},{"assetId":" x ","sortOrder":null,"position":5},
        {"mediaId":"a","sortOrder":"0x10","comparison":{"type":" alt ","item":{"assetId":" b ","caption":" cap "}}}]);
    assert_eq!(
        parse_stored_post_media_references(&rows, true),
        [
            json!({"mediaId":"x","discoverable":false}),
            json!({"mediaId":"x","discoverable":true,"sortOrder":0}),
            json!({"mediaId":"a","discoverable":true,"sortOrder":16,
            "comparison":{"type":"alt","comparisonItem":{"mediaId":"b","caption":"cap"}}}),
        ]
    );
}

#[test]
fn truncates_text_in_utf16_units() {
    assert_eq!(text_prefix("ab🦀z", 3), "ab�");
    assert_eq!(text_prefix("ab🦀z", 4), "ab🦀");
}

#[test]
fn authored_text_survives_nested_conversion_without_changing_other_limits() {
    let input = json!([{"type":"section","children":[
        {"type":"paragraph","text":"x".repeat(20_001),"html":"<i>A</i>".repeat(7_000),
         "caption":"y".repeat(2_001),"title":"z".repeat(301)},
        {"type":"quote","quote":"🦀".repeat(2_001),"html":false}
    ]}]);
    let default = parse_stored_post_blocks(&input).unwrap();
    let authored = parse_authored_post_blocks(&input).unwrap();
    let first = &authored[0]["blocks"][0];
    assert_eq!(first["blockId"], "section-1/paragraph-1");
    for key in ["text", "html"] {
        assert_eq!(first[key], input[0]["children"][0][key]);
        assert_ne!(first[key], default[0]["blocks"][0][key]);
    }
    assert_eq!(first["caption"], "y".repeat(2_000));
    assert_eq!(first["title"], "z".repeat(300));
    assert_eq!(authored[0]["blocks"][1]["quote"], "🦀".repeat(2_001));
    assert_eq!(default[0]["blocks"][1]["quote"], "🦀".repeat(2_000));
    assert!(authored[0]["blocks"][1].get("html").is_none());
}
