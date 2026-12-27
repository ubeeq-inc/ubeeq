use serde_json::{Value, json};
use ubeeq_deviantart::metadata::{
    Error,
    Observation::{Differs, Matches, Unknown},
    compare,
};

fn live() -> Value {
    json!({"destination":"deviantart","status":"live","sync":{},"metadataOverrides":{"title":"Staged"}})
}

#[test]
fn unknown_is_distinct_from_mismatch_and_never_uses_staged_values() {
    let p = live();
    assert_eq!(compare(&p, &json!({"title":"Staged"}), None), Ok(Unknown));
    assert_eq!(compare(&p, &json!({}), None), Ok(Unknown));
    let old = json!({"syncStatus":"active","externalTags":["observed"]});
    for fields in [
        json!({"title":"Staged","tags":["other"]}),
        json!({"tags":["other"],"title":"Staged"}),
    ] {
        assert_eq!(compare(&p, &fields, Some(&old)), Ok(Differs));
    }
    assert_eq!(
        compare(
            &p,
            &json!({"title":"Staged","tags":["observed"]}),
            Some(&old)
        ),
        Ok(Unknown)
    );
    assert_eq!(
        compare(&p, &json!({"future":true}), Some(&old)),
        Ok(Unknown)
    );
}

#[test]
fn evidence_is_only_for_active_live_copies() {
    let mut p = live();
    p["sync"] = json!({"reconciliation":{"remote":{"title":"Live"}}});
    let choice = json!({"title":"Live"});
    assert_eq!(compare(&p, &choice, None), Ok(Matches));
    for status in ["pending_publish", "deleted", "missing"] {
        assert_eq!(
            compare(&p, &choice, Some(&json!({"syncStatus":status}))),
            Ok(Unknown)
        );
    }
    p["status"] = json!("draft");
    assert_eq!(compare(&p, &choice, None), Ok(Unknown));
    p["status"] = json!("live");
    p["destination"] = json!("other");
    assert_eq!(compare(&p, &choice, None), Ok(Unknown));
}

#[test]
fn precedence_and_format_are_applied_to_both_values() {
    let mut p = live();
    p["sync"] = json!({"reconciliation":{"remote":{"title":"\u{feff}Cafe\u{301}\t test  ","tags":["Blue","Red"]}}});
    p["providerData"] = json!({"deviantArtOmittedTags":["red","Art"]});
    let legacy = json!({"syncStatus":"active","externalTitle":"Old","externalDescription":"<p><strong>Text</strong></p>","externalTags":[]});
    let desired = json!({"title":"Café test","tags":[" blue ","ART","blue"]});
    assert_eq!(compare(&p, &desired, Some(&legacy)), Ok(Matches));
    assert_eq!(
        compare(&p, &json!({"title":"Old"}), Some(&legacy)),
        Ok(Differs)
    );
    let choice = json!({"description":"Text"});
    assert_eq!(compare(&p, &choice, Some(&legacy)), Ok(Differs));
    p["providerData"]["deviantArtDescriptionFormat"] = json!("plain_text_v1");
    assert_eq!(compare(&p, &choice, Some(&legacy)), Ok(Matches));
    let over = "🖌".repeat(524289);
    assert_eq!(
        compare(&p, &json!({"description":over}), Some(&legacy)),
        Err(Error::InputBudget)
    );
}

#[test]
fn defaults_require_an_identified_submission_and_explicit_values_win() {
    let mut p = live();
    let all = json!({"displayResolution":null,"allowFreeDownload":false,"addWatermark":false,"allowComments":true,
      "isMature":false,"isAiGenerated":false,"noAi":false,"matureLevel":"strict","matureClassification":["ignored"]});
    for raw in [
        json!({"status":"success"}),
        json!({"status":"pending","itemid":23}),
        json!({"status":"success","itemid":0}),
    ] {
        p["providerData"] = raw;
        assert_eq!(compare(&p, &all, None), Ok(Unknown));
    }
    for raw in [
        json!({"status":"success","itemid":42}),
        json!({"status":"success","stash_itemid":"saved"}),
    ] {
        p["providerData"] = raw;
        assert_eq!(compare(&p, &all, None), Ok(Matches));
        p["providerData"]["allow_free_download"] = json!(true);
        assert_eq!(compare(&p, &all, None), Ok(Differs));
    }
    let old = json!({"syncStatus":"active","rawMetadataJson":{"display_resolution":" 640 ","mature_classification":{"1":"A","3":"b","4":"a"}}});
    assert_eq!(
        compare(
            &p,
            &json!({"displayResolution":640,"matureClassification":["b","a"]}),
            Some(&old)
        ),
        Ok(Matches)
    );
    assert_eq!(
        compare(&p, &json!({"allowFreeDownload":true}), Some(&old)),
        Ok(Unknown)
    );
    assert_eq!(
        compare(
            &p,
            &json!({"matureLevel":"moderate","matureClassification":[]}),
            None
        ),
        Ok(Matches)
    );
}
