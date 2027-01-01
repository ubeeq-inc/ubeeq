use serde_json::{Value, json};
use ubeeq_deviantart_metadata::display::{description, options, preview_candidate};

#[test]
fn known_boolean_observations_preserve_false_and_unknowns() {
    for (field, key) in [
        ("feature", "feature"),
        ("allows_comments", "allowComments"),
        ("allow_comments", "allowComments"),
        ("allowComments", "allowComments"),
        ("allow_free_download", "allowFreeDownload"),
        ("allowFreeDownload", "allowFreeDownload"),
        ("add_watermark", "addWatermark"),
        ("addWatermark", "addWatermark"),
        ("is_mature", "isMature"),
        ("isMature", "isMature"),
        ("is_ai_generated", "isAiGenerated"),
        ("isAiGenerated", "isAiGenerated"),
        ("ai_generated", "isAiGenerated"),
        ("created_with_ai", "isAiGenerated"),
        ("noai", "noAi"),
        ("noAI", "noAi"),
        ("noAi", "noAi"),
        ("no_ai", "noAi"),
    ] {
        for (expected, forms) in [
            (true, json!([true, 1, 1.0, "true", "1"])),
            (false, json!([false, 0, 0.0, "false", "0"])),
        ] {
            for input in forms.as_array().unwrap() {
                assert_eq!(options(&json!({field: input})), json!({key:expected}));
                assert_eq!(
                    options(&json!({"submission":{field: input}})),
                    json!({key:expected})
                );
            }
        }
        for wrong in json!([null, "True", " 0", 2, "yes", [], {}])
            .as_array()
            .unwrap()
        {
            assert_eq!(options(&json!({field:wrong})), json!({}));
        }
    }
}

#[test]
fn null_falls_through_but_each_alias_checks_the_root_first() {
    let v = json!({"noai":false, "noAi":true, "is_ai_generated":null,"isAiGenerated":false,
        "allows_comments":"unknown", "allow_comments":"0",
        "submission":{"noai":true,"is_ai_generated":true,"allows_comments":true,"display_resolution":900}});
    assert_eq!(
        options(&v),
        json!({"noAi":false,"isAiGenerated":true,"allowComments":false})
    );
}

#[test]
fn keep_only_known_fields_and_observed_categories() {
    let v = json!({"display_resolution":null,"displayResolution":1024,"mature_level":"  ",
        "submission":{"matureLevel":"strict", "mature_classification":["language",null,"language",4,{"ignore":true},"next"]},
        "accessToken":"private","targetStatus":"published","links":[1]});
    assert_eq!(
        options(&v),
        json!({"displayResolution":1024,"matureLevel":"strict",
        "matureClassification":["language","language","next"]})
    );
    assert_eq!(
        options(&json!({"display_resolution":"800","displayResolution":1024,
        "mature_level":"unknown","matureLevel":"strict","matureClassification":[]})),
        json!({"matureClassification":[]})
    );
    for item in [
        json!({"display_resolution":0}),
        json!({"displayResolution":-27}),
        Value::Null,
        json!([]),
        json!("x"),
    ] {
        assert_eq!(options(&item), json!({}));
    }
}

#[test]
fn descriptions_are_untrusted_text_and_preserve_spacing() {
    let v = json!({"description":"\u{feff}", "submission":{"description":"ignore","description_html":" <b>ink</b> "},"excerpt":"later"});
    assert_eq!(description(&v), Some(" <b>ink</b> "));
    assert_eq!(
        description(&json!({"artist_comments":" \n","html":"hi"})),
        Some("hi")
    );
    assert_eq!(
        description(&json!({"submission":"malformed","excerpt":"one"})),
        Some("one")
    );
    assert_eq!(description(&Value::Null), None);
}

#[test]
fn a_selected_thumbnail_is_never_replaced_by_a_larger_original() {
    let mut v = json!({"thumbs":[false,{"src":42},{"src":"untrusted"},{"src":"later"}],
        "preview":{"src":"preview"},"content":{"src":"private-original"}});
    assert_eq!(preview_candidate(&v), Some("untrusted"));
    v["thumbs"] = json!([{"src":""}]);
    assert_eq!(preview_candidate(&v), Some(""));
    v["thumbs"] = json!([]);
    assert_eq!(preview_candidate(&v), Some("preview"));
    v["preview"] = Value::Null;
    assert_eq!(preview_candidate(&v), Some("private-original"));
    assert_eq!(preview_candidate(&Value::Null), None);
}
