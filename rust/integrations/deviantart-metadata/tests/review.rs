use serde_json::{Value, json};
use ubeeq_deviantart_metadata::review::{Check, State::*, fields, galleries, merge_settings};

fn report(remote: &Value, update: Value) -> Value {
    let mut result = json!({});
    for Check { field, state } in fields(remote, &update).unwrap() {
        result[field] = json!(state);
    }
    result
}

#[test]
fn compare_only_requested_fields_under_the_plain_text_transport() {
    let actual =
        json!({"title":"Café","description":"<div>first</div> <p>last</p>","tags":["Sky","Blue"]});
    let update =
        json!({"title":" Cafe\u{301} ","description":"first\n\nlast","tags":[" blue","sky","SKY"]});
    assert_eq!(
        report(&actual, update),
        json!({"title":"matches","description":"matches","tags":"matches"})
    );
    assert_eq!(
        report(&actual, json!({"title":"café"})),
        json!({"title":"differs"})
    );
    let link = json!({"description":"<a href='https://example.test/one'>item</a>"});
    assert_eq!(
        report(
            &link,
            json!({"description":"<a href='https://example.test/two'>item</a>"})
        ),
        json!({"description":"differs"})
    );
    assert_eq!(
        report(&json!({}), json!({"description":"","tags":[]})),
        json!({"description":"unknown","tags":"unknown"})
    );
}

#[test]
fn check_aliases_at_both_levels_and_detect_contradictory_labels() {
    for (field, alias) in [
        ("allowComments", "allows_comments"),
        ("addWatermark", "add_watermark"),
        ("allowFreeDownload", "allow_free_download"),
        ("isAiGenerated", "created_with_ai"),
        ("isMature", "is_mature"),
        ("noAi", "noAI"),
    ] {
        let update = json!({(field):false});
        for evidence in [json!(false), json!("false"), json!("0"), json!(0)] {
            for raw in [
                json!({(alias):evidence}),
                json!({"submission":{(alias):evidence}}),
            ] {
                let actual = json!({"rawMetadata":raw});
                assert_eq!(fields(&actual, &update).unwrap()[0].state, Matches);
                assert_eq!(
                    fields(&actual, &json!({(field):true})).unwrap()[0].state,
                    Differs
                );
            }
        }
        for raw in [
            json!({}),
            json!({(field):"perhaps"}),
            json!({(alias):false,(field):true}),
            json!({(field):"0","submission":{(field):1}}),
        ] {
            let actual = json!({"rawMetadata":raw});
            assert_eq!(fields(&actual, &update).unwrap()[0].state, Unknown);
        }
    }
}

#[test]
fn classification_sets_handle_sparse_maps_and_inactive_choices() {
    let actual = json!({"rawMetadata":{"is_mature":false,"submission":{"mature_level":" strict ","mature_classification":{"128":"Gore","1":"language"}}}});
    let update = json!({"matureLevel":"strict","matureClassification":["Language","gore"]});
    assert_eq!(
        report(&actual, update),
        json!({"matureLevel":"matches","matureClassification":"matches"})
    );
    let off = json!({"isMature":false,"matureLevel":"moderate","matureClassification":[]});
    assert_eq!(
        report(&actual, off),
        json!({"isMature":"matches","matureLevel":"inactive","matureClassification":"inactive"})
    );
    let malformed = json!({"rawMetadata":{"matureClassification":{"other":"unknown"}}});
    assert_eq!(
        fields(&malformed, &json!({"matureClassification":[]})).unwrap()[0].state,
        Unknown
    );
}

#[test]
fn check_display_codes_widths_and_explicit_original() {
    for (code, width) in [0, 400, 600, 800, 900, 1024, 1280, 1600, 1920]
        .into_iter()
        .enumerate()
    {
        let update = json!({"displayResolution":(width!=0).then_some(width)});
        for value in [json!(width), json!(code), json!(code.to_string())] {
            let actual = json!({"rawMetadata":{"submission":{"display_resolution":value}}});
            assert_eq!(fields(&actual, &update).unwrap()[0].state, Matches);
        }
        assert_eq!(
            fields(
                &json!({"rawMetadata":{"display_resolution":false}}),
                &update
            )
            .unwrap()[0]
                .state,
            Unknown
        );
    }
}

#[test]
fn gallery_membership_needs_both_positive_and_negative_observations() {
    let previous = vec!["old".into(), "keep".into()];
    let wanted = vec!["KEEP".into(), "new".into()];
    let evidence = vec![
        ("keep".into(), true),
        ("NEW".into(), true),
        ("new".into(), false),
    ];
    let statuses = galleries(&previous, &wanted, &evidence).unwrap();
    assert_eq!(
        statuses
            .iter()
            .map(|c| (c.id.as_str(), c.expected, c.state))
            .collect::<Vec<_>>(),
        vec![
            ("keep", true, Matches),
            ("new", true, Unknown),
            ("old", false, Unknown)
        ]
    );
    assert_eq!(
        galleries(&previous, &[], &[("old".into(), true)]).unwrap()[1].state,
        Differs
    );
    assert_eq!(
        galleries(&previous, &[], &[("old".into(), false)]).unwrap()[1].state,
        Matches
    );
    assert!(galleries(&previous, &[], &[("foreign".into(), false)]).is_err());
    assert!(galleries(&["".into()], &[], &[]).is_err());
    let summary = json!({"collectionExternalIds":["keep","new"]});
    assert_eq!(fields(&summary, &summary).unwrap()[0].state, Unknown);
}

#[test]
fn invalid_or_unrecognized_edits_never_mean_success() {
    for update in [
        json!(null),
        json!({}),
        json!({"tag":[]}),
        json!({"isAiGenerated":"false"}),
        json!({"title":1}),
        json!({"tags":[false]}),
        json!({"displayResolution":0}),
        json!({"collectionExternalIds":[" bad"]}),
        json!({"matureLevel":false}),
    ] {
        assert!(fields(&json!({}), &update).is_err());
    }
}

#[test]
fn observed_options_only_replace_corresponding_settings() {
    let prior = json!({"submission":{"noAi":false,"allowComments":true,"title":"retained"},
        "imageRendition":{"choice":"old"},"is_ai_generated":true,"no_ai":false,"oldSetting":1});
    let raw = json!({"submission":{"noAI":true,"allows_comments":0},"isAiGenerated":true,
        "created_with_ai":"0","displayResolution":"3","matureClassification":{"1":"language","0":"GORE"},
        "matureLevel":"strict","content":{"src":"untrusted"},"imageRendition":{"choice":"replace"}});
    let projected = merge_settings(&json!({}), &raw).unwrap();
    assert_eq!(
        projected,
        json!({"noai":true,"allows_comments":false,"display_resolution":800,
        "mature_classification":["gore","language"],"mature_level":"strict"})
    );
    let merged = merge_settings(&prior, &raw).unwrap();
    assert_eq!(merged["submission"], json!({"title":"retained"}));
    assert_eq!(merged["imageRendition"], prior["imageRendition"]);
    assert_eq!(merged["is_ai_generated"], true);
    assert_eq!(merged["oldSetting"], 1);
    assert!(merged.get("content").is_none());
    assert!(merged.get("no_ai").is_none());
    assert_eq!(merge_settings(&merged, &raw).unwrap(), merged);
}
#[test]
fn missing_invalid_and_conflicting_values_never_become_fresh_settings() {
    let raw = json!({"mature_level":"typo","mature_classification":["language","unknown"],
        "allow_free_download":false,"allowFreeDownload":true,"feature":42,
        "is_mature":"0","add_watermark":"false","displayResolution":0});
    let old = json!({"allowFreeDownload":true,"feature":true,"matureLevel":"strict"});
    let merged = merge_settings(&old, &raw).unwrap();
    assert_eq!(
        merged,
        json!({"allowFreeDownload":true,"feature":true,"matureLevel":"strict",
        "is_mature":false,"add_watermark":false,"display_resolution":0})
    );
    assert!(merge_settings(&Value::Null, &raw).is_err());
    assert!(merge_settings(&old, &json!([])).is_err());
}
