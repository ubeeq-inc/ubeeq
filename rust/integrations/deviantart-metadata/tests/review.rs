use serde_json::{Value, json};
use ubeeq_deviantart_metadata::review::{Check, State::*, fields, galleries};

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
