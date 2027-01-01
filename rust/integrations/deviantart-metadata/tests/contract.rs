use serde_json::{Value, json};
use ubeeq_deviantart_metadata::{
    defaults::{self, Group, Labels, Mode, Omission},
    gallery::{create_form, publication_form},
    public_ai_labels,
};

fn labels(html: &str) -> Value {
    json!(public_ai_labels(
        html,
        "https://www.deviantart.com/example/art/pine-142/"
    ))
}

#[test]
fn label_evidence_stays_on_one_exact_page() {
    let page = r#"{"deviationId":142,"title":"braces } {","ignored":{"isAiGenerated":true},"isAiGenerated":false,"isAiUseDisallowed":true}"#;
    let result = json!({"isAiGenerated":false,"noAi":true});
    assert_eq!(labels(page), result);
    assert_eq!(labels(&page.replace('"', "\\\"")), result);
    assert_eq!(labels(&format!("{page} {page}")), result);
    assert_eq!(
        labels(&format!("{page} {}", page.replace("false", "true"))),
        json!({})
    );
    assert_eq!(labels(&format!("{page} {{\"deviationId\":142,")), json!({}));
    assert_eq!(
        labels(
            r#"{"deviationId":1420,"isAiGenerated":true}{"deviationId":142,"isAiGenerated":"true"}"#
        ),
        json!({})
    );
    for url in [
        "https://deviantart.com.proxy.invalid/art/pine-142",
        "http://deviantart.com/art/pine-142",
        "https://unrelated.test/x-142",
        "https://deviantart.com/example/?id=142",
        "/x-142",
    ] {
        assert_eq!(json!(public_ai_labels(page, url)), json!({}));
    }
}

#[test]
fn the_page_limit_uses_utf16_units() {
    let mut record = String::from(r#"{"deviationId":142,"isAiGenerated":true,"title":""#);
    let padding = 5000 - record.len() - 2;
    record.push_str(&"🌲".repeat(padding / 2));
    if padding % 2 != 0 {
        record.push('x');
    }
    record.push_str("\"}");
    assert_eq!(record.encode_utf16().count(), 5000);
    assert_eq!(labels(&record), json!({"isAiGenerated":true}));
    record.insert(record.len() - 2, 'x');
    assert_eq!(labels(&record), json!({}));
}

#[test]
fn gallery_limits_do_not_widen_visibility() {
    let parent = "ab19cdef-0000-9999-bbcc-1234567890ab";
    assert_eq!(
        create_form(
            &json!({"name":"  Autumn & spring  ","description":"","parentFolderId":parent})
        )
        .unwrap(),
        format!("folder=Autumn+%26+spring&description=&parent_folderid={parent}")
    );
    for kind in ["premium", "watchers_only"] {
        assert_eq!(
            create_form(&json!({"kind":kind})).unwrap_err().code,
            "unsupported_gallery"
        );
    }
    for bad in [
        json!({"kind":null,"name":"name"}),
        json!({"name":"\tname"}),
        json!({"name":"🌲".repeat(26)}),
        json!({"name":"folder","parentFolderId":false}),
    ] {
        assert_eq!(create_form(&bad).unwrap_err().code, "invalid_gallery");
    }
    assert!(create_form(&json!({"name":"🌲".repeat(25)})).is_ok());
}

#[test]
fn featured_and_folder_order_are_independent() {
    assert_eq!(publication_form(&[], true).unwrap(), "feature=true");
    assert!(publication_form(&[], false).is_err());
    assert!(publication_form(&vec!["one".into(); 161], true).is_err());
    assert!(publication_form(&[" ".into()], true).is_err());
    assert_eq!(
        publication_form(&["b".into(), "a".into(), "b".into()], false).unwrap(),
        "feature=false&galleryids%5B%5D=b&galleryids%5B%5D=a"
    );
}

#[test]
fn saved_tags_keep_unicode_and_first_occurrence_order() {
    let raw = json!([
        "\u{feff}Snow\t day  ",
        "snow_day",
        "雪",
        "Å",
        "å",
        "  ",
        "Ⅳ"
    ]);
    assert_eq!(
        defaults::normalize_tags(&raw).unwrap(),
        ["Snow_day", "雪", "Å", "Ⅳ"]
    );
    assert!(defaults::normalize_tags(&json!(["x".repeat(65)])).is_err());
    assert!(defaults::normalize_tags(&json!(["invalid!"])).is_err());
    assert!(defaults::normalize_tags(&json!(["a\u{85}b"])).is_err());
    assert!(defaults::normalize_tags(&json!(vec!["tag"; 31])).is_err());
    assert!(defaults::normalize_tags(&json!(["tag", null])).is_err());
    let tags: Vec<_> = (0..30).map(|i| format!("tag{i}")).collect();
    assert_eq!(defaults::merge_tags(&tags, &["TAG3".into()]).unwrap(), tags);
    assert!(defaults::merge_tags(&tags, &["new".into()]).is_err());
}

#[test]
fn omissions_are_supplied_by_the_caller() {
    let tags = ["Keep", "HOLD", "skip", " Hold ", "Keep"].map(String::from);
    let mut read = Vec::new();
    let selection = defaults::tag_selection(&tags, |tag| {
        read.push(tag.to_owned());
        match tag {
            "hold" => Some(Omission::ReportedUnaccepted),
            "skip" => Some(Omission::RepeatedOmission),
            _ => None,
        }
    });
    assert_eq!(read, ["keep", "hold", "skip"]);
    assert_eq!(
        selection,
        json!({"tags":["Keep","Keep"],"omissions":[{"tag":"hold","reason":"reported_unaccepted"},{"tag":"skip","reason":"repeated_omission"}]})
    );
    assert_eq!(
        defaults::tag_selection(&tags, |_| None)["tags"],
        json!(tags)
    );
}

#[test]
fn edit_only_the_selected_preference() {
    let saved = Labels::from_preset(Some(
        &json!({"matureClassification":["language","gore","language"],"accessToken":"private"}),
    ))
    .unwrap();
    let changed = saved
        .patch("noAi", &json!({"noAi":true,"isAiGenerated":true}))
        .unwrap();
    assert!(changed.no_ai);
    assert!(!changed.is_ai_generated);
    let dto = json!(changed);
    assert_eq!(dto["matureClassification"], json!(["gore", "language"]));
    assert!(!dto.to_string().contains("private"));
    assert!(
        Labels::normalize(&dto, false)
            .unwrap()
            .mature_classification
            .is_empty()
    );
    assert!(changed.patch("unknown", &json!({})).is_err());
    assert!(changed.patch("isMature", &json!({"isMature":1})).is_err());
    assert!(Labels::normalize(&json!({"noAi":false}), true).is_err());
    for key in [
        json!({"matureLevel":{"moderate":null}}),
        json!({"matureClassification":[{"language":null}]}),
        json!({"matureClassification":["other"]}),
    ] {
        assert!(Labels::from_preset(Some(&key)).is_err());
    }
}

#[test]
fn group_selection_and_changes_preserve_explicit_false() {
    for bad in [
        json!([]),
        json!(["AI"]),
        json!([{"mature":null}]),
        json!(["ai", null]),
    ] {
        assert!(defaults::groups(&bad).is_err());
    }
    let groups = defaults::groups(&json!(["noai", "ai", "mature", "ai"])).unwrap();
    assert_eq!(json!(groups), json!(["ai", "mature", "noai"]));
    let metadata = json!({"is_ai_generated":false,"noAi":true,"isMature":true,"mature_level":"strict","internal":"private"});
    let overrides = json!({"is_mature":false,"noai":null,"noAi":null});
    let defaults = Labels::from_preset(Some(&json!({"isAiGenerated":true,"noAi":true}))).unwrap();
    let fill =
        defaults::label_change(&defaults, Mode::Fill, &groups, &metadata, &overrides).unwrap();
    assert_eq!(fill.labels, json!({"noAi":true}));
    assert_eq!(fill.existing_labels, json!({"noAi":null}));
    let replace =
        defaults::label_change(&defaults, Mode::Replace, &groups, &metadata, &overrides).unwrap();
    assert_eq!(replace.labels, json!(defaults));
    assert_eq!(
        replace.existing_labels,
        json!({"isAiGenerated":false,"noAi":null,"isMature":false,"matureLevel":"strict","matureClassification":null})
    );
    assert_eq!(
        defaults::label_change(
            &defaults,
            Mode::Fill,
            &[Group::Ai].into(),
            &metadata,
            &overrides
        )
        .unwrap()
        .labels,
        json!({})
    );
}

#[test]
fn unrecognized_review_values_cannot_leak_provider_payloads() {
    let selected = defaults::groups(&json!(["ai", "noai", "mature"])).unwrap();
    for invalid in [
        json!({"is_ai_generated":{"private":"nested"}}),
        json!({"noAi":"secret"}),
        json!({"mature_level":123}),
        json!({"mature_classification":["unrecognized"]}),
    ] {
        let result = defaults::label_change(
            &Labels::default(),
            Mode::Replace,
            &selected,
            &invalid,
            &Value::Null,
        );
        let message = result.unwrap_err();
        assert!(!message.contains("private") && !message.contains("secret"));
    }
}
