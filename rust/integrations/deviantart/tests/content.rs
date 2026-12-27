use serde_json::json;
use ubeeq_deviantart::metadata::{comparable, description, plain_text};

#[test]
fn content_comparison_preserves_raw_evidence_and_distinguishes_formats() {
    let data = json!({"providerData":{"deviantArtOmittedTags":["  First  ",5],"deviantArtDescriptionFormat":"plain_text_v1"}});
    let raw = json!({"title":"one \n two","description":"<p>Test &amp; text</p>","tags":["FIRST","keep","First ","keep",3],"other":null});
    let plain = comparable(&data, &raw).unwrap();
    assert_eq!(plain["tags"], json!(["keep", "keep", 3]));
    assert_eq!(plain["title"], "one two");
    assert_eq!(
        plain["description"],
        plain_text(raw["description"].as_str().unwrap()).unwrap()
    );
    assert!(plain.get("other").unwrap().is_null());
    let rich = comparable(&json!({}), &raw).unwrap();
    assert_eq!(
        rich["description"],
        description(raw["description"].as_str().unwrap()).unwrap()
    );
    assert_eq!(rich["tags"], json!(["FIRST", "keep", "First ", "keep", 3]));
    assert!(comparable(&data, &json!(false)).is_err());
}
