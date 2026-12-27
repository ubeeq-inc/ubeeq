use serde_json::{Value, json};
use ubeeq_creator_collections::{
    Error, Scope,
    defaults::{Decision, FIELDS, Skip},
};

const NOW: &str = "2026-06-01T09:45:00.000Z";
fn scope() -> Scope<'static> {
    Scope::authorize("t", "c", true).unwrap()
}
fn collection() -> Value {
    json!({"tenantId":"t","creatorId":"c","collectionId":"k","revision":13,
        "workDefaults":{"revision":5,"values":{"title":"Ignored","description":"Introduction",
            "tags":["one","two"],"isAiGenerated":true,"isMature":true,"allowComments":false},
        "destinations":[]}})
}
fn row() -> Value {
    json!({"collectionId":"k","workId":"w"})
}
fn work() -> Value {
    json!({"tenantId":"t","creatorId":"c","workId":"w","revision":7,"title":"Mine",
        "origin":{"type":"local"},"status":"draft","contentRating":"general","aiDisclosure":"none",
        "tags":[],"aiProvenance":{"assertion":"none","sources":[{"kind":"source","assertion":"none"}]}})
}
fn profile() -> Value {
    json!({"shared":{"title":"Mine","description":"","tags":[],"isMature":false,"isAiGenerated":false},
        "overrides":[{"destination":"site","values":{"allowComments":true}}]})
}
fn changed(c: &Value, w: &Value) -> (Value, Vec<&'static str>) {
    let member = scope().member(c, &row(), w).unwrap();
    let profile = w.get("fieldMetadata").cloned().unwrap_or_else(profile);
    let Decision::Change { work, fields } = member.apply(profile, false, NOW).unwrap() else {
        panic!()
    };
    (work, fields)
}

#[test]
fn public_fields_are_applied_in_order_preserving_overrides_and_sources() {
    let w = work();
    let (applied, fields) = changed(&collection(), &w);
    assert_eq!(
        fields,
        [
            "description",
            "tags",
            "isMature",
            "isAiGenerated",
            "allowComments"
        ]
    );
    assert!(!FIELDS.contains(&"title"));
    assert_eq!(applied["revision"], 8);
    assert_eq!(applied["updatedAt"], NOW);
    assert_eq!(applied["title"], "Mine");
    assert_eq!(
        applied["fieldMetadata"]["overrides"],
        profile()["overrides"]
    );
    assert_eq!(applied["fieldMetadata"]["shared"]["allowComments"], false);
    assert_eq!(applied["contentRating"], "mature");
    assert_eq!(applied["aiDisclosure"], "ai-generated");
    assert_eq!(
        applied["aiProvenance"]["sources"][0],
        w["aiProvenance"]["sources"][0]
    );
    assert_eq!(
        applied["aiProvenance"]["sources"][1],
        json!({"kind":"creator","assertion":"ai-generated","assertedAt":NOW,"basis":"collection-defaults"})
    );
    assert_eq!(applied["collectionDefaultsSource"]["revision"], 5);
    assert_eq!(
        applied["collectionDefaultsSource"]["appliedContentRating"],
        "mature"
    );
    assert_eq!(w["revision"], 7);
    assert_eq!(
        scope()
            .member(&collection(), &row(), &applied)
            .unwrap()
            .apply(applied["fieldMetadata"].clone(), false, NOW)
            .unwrap(),
        Decision::Skip(Skip::Unchanged)
    );
}

#[test]
fn a_personal_edit_or_changed_disclosure_is_never_reclaimed() {
    let mut c = collection();
    let (mut w, _) = changed(&c, &work());
    w["tags"] = json!(["two", "one"]);
    w["contentRating"] = json!("graphic");
    w["aiDisclosure"] = json!("ai-assisted");
    w["fieldMetadata"]["shared"]["allowComments"] = json!(true);
    w["fieldMetadata"]["shared"]["tags"] = w["tags"].clone();
    w["fieldMetadata"]["shared"]["isAiGenerated"] = json!(false);
    c["workDefaults"]["values"] = json!({"tags":["new"],"description":"Revised","isMature":false,"isAiGenerated":false,"allowComments":false});
    let (next, fields) = changed(&c, &w);
    assert_eq!(fields, ["description"]);
    for field in ["tags", "contentRating", "aiDisclosure", "aiProvenance"] {
        assert_eq!(next[field], w[field]);
    }
    assert_eq!(next["fieldMetadata"]["shared"]["allowComments"], true);
    assert_eq!(
        next["collectionDefaultsSource"]["values"]["tags"],
        json!(["one", "two"])
    );
    assert_eq!(next["description"], "Revised");
}

#[test]
fn changed_ratings_require_exact_original_classification_even_if_flags_match() {
    let mut c = collection();
    c["workDefaults"]["values"] =
        json!({"isMature":false,"isAiGenerated":false,"description":"Apply"});
    let (mut w, _) = changed(&c, &work());
    w["aiDisclosure"] = json!("ai-assisted");
    c["workDefaults"]["values"] = json!({"isAiGenerated":true,"isMature":true});
    let (next, fields) = changed(&c, &w);
    assert_eq!(fields, ["isMature"]);
    assert_eq!(next["contentRating"], "mature");
    assert_eq!(next["aiDisclosure"], "ai-assisted");
    assert_eq!(next["aiProvenance"], w["aiProvenance"]);
}

#[test]
fn existing_body_explicit_false_null_and_import_assertions_win() {
    let mut w = work();
    w["body"] = json!([{"text":"Already written"}]);
    w["fieldMetadata"] = profile();
    w["fieldMetadata"]["shared"]["displayResolution"] = json!(null);
    let mut c = collection();
    c["workDefaults"]["values"]["displayResolution"] = json!(1024);
    let (next, fields) = changed(&c, &w);
    assert_eq!(fields, ["tags", "allowComments"]);
    assert!(next.get("description").is_none());
    assert!(next["fieldMetadata"]["shared"]["displayResolution"].is_null());
    w.as_object_mut().unwrap().remove("fieldMetadata");
    w["origin"] = json!({"type":"import","platform":"external"});
    assert_eq!(
        changed(&c, &w).1,
        ["tags", "displayResolution", "allowComments"]
    );
}

#[test]
fn release_keeps_customizations_and_is_idempotent() {
    let c = collection();
    let (mut w, _) = changed(&c, &work());
    w["description"] = json!("Retained");
    let Decision::Change {
        work: released,
        fields,
    } = scope()
        .member(&c, &row(), &w)
        .unwrap()
        .release(NOW)
        .unwrap()
    else {
        panic!()
    };
    assert!(fields.is_empty());
    w.as_object_mut()
        .unwrap()
        .remove("collectionDefaultsSource");
    w["revision"] = json!(9);
    assert_eq!(w, released);
    assert_eq!(
        scope()
            .member(&c, &row(), &released)
            .unwrap()
            .release(NOW)
            .unwrap(),
        Decision::Skip(Skip::NotSupplied)
    );
}

#[test]
fn another_source_link_and_closed_work_prevent_inheritance() {
    for (k, v, skip) in [
        (
            "collectionDefaultsSource",
            json!({"collectionId":"other"}),
            Skip::OtherSource,
        ),
        (
            "sharedMetadataLink",
            json!({"workId":"original"}),
            Skip::Linked,
        ),
        ("status", json!("deleted"), Skip::Unavailable),
        ("status", json!("archived"), Skip::Unavailable),
    ] {
        let mut w = work();
        w[k] = v;
        let c = collection();
        let member = scope().member(&c, &row(), &w).unwrap();
        assert_eq!(member.skip(), Some(skip));
        assert_eq!(
            member.apply(Value::Null, true, NOW).unwrap(),
            Decision::Skip(skip)
        );
    }
    let mut c = collection();
    c.as_object_mut().unwrap().remove("workDefaults");
    assert_eq!(
        scope().member(&c, &row(), &work()).unwrap().skip(),
        Some(Skip::Unconfigured)
    );
}

#[test]
fn only_new_account_pairs_can_be_staged_even_for_disabled_or_removed_rows() {
    let mut c = collection();
    c["workDefaults"]["values"] = json!({});
    c["workDefaults"]["destinations"] = json!([
        {"destination":"site"},{"destination":"remote","integrationAccountId":"a"},
        {"destination":"remote","integrationAccountId":"b"},{"destination":"remote","integrationAccountId":"c"},
        {"destination":"remote","integrationAccountId":"c"}]);
    let mut w = work();
    w["origin"] = json!({"type":"import","platform":"remote","integrationAccountId":"a"});
    let member = scope().member(&c, &row(), &w).unwrap();
    let intents =
        [json!({"workId":"w","tenantId":"t","creatorId":"c","destination":"site","enabled":false})];
    let pubs = [
        json!({"workId":"w","tenantId":"t","destination":"remote","integrationAccountId":"b","status":"removed"}),
    ];
    let chosen = member.missing_destinations(&intents, &pubs).unwrap();
    assert_eq!(chosen, vec![&c["workDefaults"]["destinations"][3]]);
    assert_eq!(
        member.apply(profile(), false, NOW).unwrap(),
        Decision::Skip(Skip::Unchanged)
    );
    let Decision::Change { work, fields } = member.apply(profile(), true, NOW).unwrap() else {
        panic!()
    };
    assert_eq!(work["revision"], 8);
    assert!(fields.is_empty());
    assert_eq!(intents[0]["enabled"], false);
    for field in ["tenantId", "creatorId", "workId"] {
        let mut bad = intents[0].clone();
        bad[field] = json!("other");
        assert_eq!(member.missing_destinations(&[bad], &[]), Err(Error::Denied));
    }
}

#[test]
fn membership_and_record_scopes_must_agree() {
    for field in ["creatorId", "tenantId"] {
        let mut w = work();
        w[field] = json!("other");
        let mut m = row();
        m[field] = json!("other");
        let mut c = collection();
        c[field] = json!("other");
        assert!(scope().member(&collection(), &row(), &w).is_err());
        assert!(scope().member(&collection(), &m, &work()).is_err());
        assert!(scope().member(&c, &row(), &work()).is_err());
    }
    for field in ["collectionId", "workId"] {
        let mut m = row();
        m[field] = json!("other");
        assert!(matches!(
            scope().member(&collection(), &m, &work()),
            Err(Error::InvalidWorks)
        ));
    }
}

#[test]
fn invalid_evidence_cannot_reset_the_record() {
    for (field, value) in [
        ("revision", json!(9_007_199_254_740_991u64)),
        ("aiProvenance", json!({"sources":"lost"})),
        (
            "collectionDefaultsSource",
            json!({"collectionId":"k","values":[]}),
        ),
    ] {
        let mut w = work();
        w[field] = value;
        assert_eq!(
            scope()
                .member(&collection(), &row(), &w)
                .unwrap()
                .apply(profile(), true, NOW),
            Err(Error::InvalidRecord)
        );
    }
}
