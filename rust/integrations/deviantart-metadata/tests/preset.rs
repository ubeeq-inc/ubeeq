use serde_json::{Value, json};
use ubeeq_deviantart_metadata::preset::{normalize, target};

#[test]
fn only_explicit_publish_is_preserved() {
    assert_eq!(target(&json!({})), Ok("draft"));
    assert_eq!(
        normalize(&json!({"defaultTags":["sky"]}), true).unwrap()["targetStatus"],
        "draft"
    );
    for name in ["draft", "published"] {
        let preset = json!({"targetStatus":name,"defaultTags":[]});
        assert_eq!(target(&preset), Ok(name));
        assert_eq!(normalize(&preset, true).unwrap()["targetStatus"], name);
    }
    for unknown in [
        Value::Null,
        json!(""),
        json!("publish"),
        json!("Published"),
        json!(" published "),
        json!({"status":"draft"}),
        json!(true),
        json!(0),
    ] {
        let invalid = json!({"targetStatus":unknown});
        assert!(target(&invalid).is_err());
        assert!(normalize(&invalid, true).is_err());
    }
    for wrong in [Value::Null, json!([]), json!("draft"), json!(1)] {
        assert!(normalize(&wrong, true).is_err());
    }
}

#[test]
fn editor_supplies_the_featured_default_and_invalid_placement_is_rejected() {
    assert!(normalize(&json!({}), false).is_err());
    let next = normalize(
        &json!({"galleryExternalCollectionIds":[" b ","a","b",true,""]}),
        false,
    )
    .unwrap();
    assert_eq!(next["feature"], false);
    assert_eq!(next["galleryExternalCollectionIds"], json!(["b", "a"]));
    assert!(normalize(&json!({"feature":false}), true).is_err());
    assert!(normalize(&json!({"feature":"false"}), true).is_err());
    let ids: Vec<_> = (0..161).map(|v| v.to_string()).collect();
    assert!(normalize(&json!({"galleryExternalCollectionIds":ids}), true).is_err());
    assert!(
        normalize(
            &json!({"galleryExternalCollectionIds":["a".repeat(201)]}),
            true
        )
        .is_err()
    );
}

#[test]
fn preset_tags_preserve_case_order_and_utf16_boundaries() {
    let edge = "a".repeat(63);
    let value=normalize(&json!({"defaultTags":["\u{feff}one \t two ","one_two","One_two",null,format!("{edge}🌲"),format!("{edge}   more")]}),true).unwrap();
    assert_eq!(
        value["defaultTags"],
        json!(["one_two", "One_two", edge, format!("{edge}_")])
    );
    let tags: Vec<_> = (0..40).map(|n| format!("tag {n}")).collect();
    let limited = normalize(&json!({"defaultTags":tags}), true).unwrap();
    assert_eq!(limited["defaultTags"].as_array().unwrap().len(), 30);
    assert_eq!(limited["defaultTags"][29], "tag_29");
}

#[test]
fn width_controls_the_watermark_and_outputs_are_allowlisted() {
    for width in [400, 600, 800, 900, 1024, 1280, 1600, 1920] {
        let next = normalize(
            &json!({"displayResolution":width,"addWatermark":true}),
            true,
        )
        .unwrap();
        assert_eq!(next["displayResolution"], width);
        assert_eq!(next["addWatermark"], true);
    }
    for invalid in [json!(550), json!("600"), Value::Null, json!(800.5)] {
        let next=normalize(&json!({"displayResolution":invalid,"addWatermark":true,"rawPayload":"not-returned","titleFormat":"host","sourceFileMode":"host"}),true).unwrap();
        assert!(next.get("displayResolution").is_none());
        assert_eq!(next["addWatermark"], false);
        assert!(
            next.get("titleFormat").is_none()
                && next.get("sourceFileMode").is_none()
                && next.get("rawPayload").is_none()
        );
    }
}

#[test]
fn classification_and_rights_are_independent_and_idempotent() {
    let mut request = json!({"isMature":false,"matureLevel":"strict","matureClassification":["language","other","gore","language"],"noAi":true,"isAiGenerated":true,"allowFreeDownload":"true"});
    let defaults = normalize(&request, true).unwrap();
    assert_eq!(defaults["matureClassification"], json!([]));
    assert_eq!(defaults["allowFreeDownload"], false);
    request["isMature"] = json!(true);
    let output = normalize(&request, true).unwrap();
    assert_eq!(output["matureLevel"], "strict");
    assert_eq!(output["matureClassification"], json!(["language", "gore"]));
    assert_eq!(output["isAiGenerated"], true);
    assert_eq!(output["noAi"], true);
    assert_eq!(normalize(&output, false).unwrap(), output);
}
