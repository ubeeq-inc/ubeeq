use super::*;

fn normalized(v: &Value) -> Result<Value, Error> {
    let text = v["text"].as_str().ok_or(Error::InvalidSelection)?;
    Ok(json!({"text":text}))
}
fn input() -> Value {
    let mut data = json!({
        "publication":{"tenantId":"t","creatorId":"c","workId":"w","publicationId":"p","connectionId":"a","destination":"service"},
        "work":{"tenantId":"t","creatorId":"c","workId":"w","preferences":{}},
        "connection":{"tenantId":"t","creatorId":"c","connectionId":"a","destination":"service"},
        "creator":{"tenantId":"t","creatorId":"c","revision":7,"preferences":{"platforms":{"service":"reduced"},"watermark":{"text":"Creator"}}},
        "collections":[],
        "platform":{"variant":"original"},
        "variants":{}
    });
    for v in VARIANTS {
        data["variants"][v] = json!({"enabled":true,"available":true,"recipeFingerprint":v,"width":300,"height":240,"privateKey":"private-location"});
    }
    data
}
fn member(id: &str) -> Value {
    json!({"tenantId":"t","creatorId":"c","collectionId":id,"workIds":["w"],"preferences":{"default":"share","watermark":{"text":"Collection"}}})
}

#[test]
fn valid_identifiers_count_utf16_units_and_ecmascript_whitespace() {
    for ok in [
        "x".to_owned(),
        "🌲".repeat(100),
        "\u{85}x".to_owned(),
        "a b".to_owned(),
    ] {
        assert!(is_identifier(&json!(ok)));
    }
    for bad in [
        "",
        "x\u{7f}y",
        "\u{feff}a",
        " x",
        "x\t",
        "a\nb",
        &"🌲".repeat(101),
    ] {
        assert!(!is_identifier(&json!(bad)));
    }
}

#[test]
fn canonical_representation_orders_numeric_keys_and_utf16() {
    let data = json!({"10":1,"2":2,"1e0":null,"😀":-0.0,"\u{e000}":[1e-7,1e-6,1e21]});
    assert_eq!(
        canonical_json(&data).unwrap(),
        "{\"2\":2,\"10\":1,\"1e0\":null,\"😀\":0,\"\u{e000}\":[1e-7,0.000001,1e+21]}"
    );
    assert_eq!(
        fingerprint(&json!({})).unwrap(),
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );
}

#[test]
fn schema_requires_the_validator_and_explicit_modes() {
    let mut s = inherited_selection();
    s["watermark"] = json!({"mode":"override","value":{"text":"mark","unrelated":true}});
    assert_eq!(
        validate_selection(&s, &normalized).unwrap()["watermark"]["value"],
        json!({"text":"mark"})
    );
    assert_eq!(
        validate_selection(&s, &|_| Err(Error::InvalidSelection)),
        Err(Error::InvalidSelection)
    );
    s["variant"]["value"] = json!("original");
    assert_eq!(
        validate_selection(&s, &normalized),
        Err(Error::InvalidSelection)
    );
    assert_eq!(configuration_revision(&json!({})), Ok(0));
    for bad in [
        json!(-1),
        json!(null),
        json!(1.5),
        json!(9_007_199_254_740_992u64),
    ] {
        assert_eq!(
            configuration_revision(&json!({"configurationRevision":bad})),
            Err(Error::InvalidRevision)
        );
    }
}

#[test]
fn rejects_wrong_bindings_before_validating_settings() {
    for (row, field) in [
        ("publication", "tenantId"),
        ("publication", "workId"),
        ("connection", "connectionId"),
        ("connection", "destination"),
        ("creator", "creatorId"),
        ("work", "tenantId"),
    ] {
        let mut data = input();
        data[row][field] = json!("other");
        data["publication"]["configurationRevision"] = json!(-1);
        assert_eq!(resolve(&data, &normalized), Err(Error::NotFound));
    }
}

#[test]
fn selection_keeps_independent_watermark_and_variant_provenance() {
    let mut data = input();
    data["collections"] = json!([member("one")]);
    data["work"]["preferences"] =
        json!({"connections":{"a":"share-alternate"},"default":"original"});
    let r = resolve(&data, &normalized).unwrap();
    assert_eq!(r["variant"], "share-alternate");
    assert_eq!(
        r["provenance"]["variant"],
        json!({"id":"w","scope":"connection","source":"work"})
    );
    assert_eq!(r["watermark"]["text"], "Collection");
    assert_eq!(r["provenance"]["context"]["scope"], "sole-membership");
    assert!(!r.to_string().contains("private-location"));
    data["publication"]["imageSelection"] = inherited_selection();
    data["publication"]["imageSelection"]["variant"] =
        json!({"mode":"override","value":"original"});
    data["variants"]["original"]["watermarkEnabled"] = json!(true);
    let original = resolve(&data, &normalized).unwrap();
    assert_eq!(original["watermarkDormant"], true);
    data["collections"][0]["preferences"]["watermark"]["text"] = json!("edited");
    let dormant = resolve(&data, &normalized).unwrap();
    assert_eq!(original["imageFingerprint"], dormant["imageFingerprint"]);
    assert_eq!(
        original["dependencyFingerprint"],
        dormant["dependencyFingerprint"]
    );
    data["publication"]["configurationRevision"] = json!(1);
    let newer = resolve(&data, &normalized).unwrap();
    assert_eq!(newer["imageFingerprint"], dormant["imageFingerprint"]);
    assert_ne!(
        newer["dependencyFingerprint"],
        dormant["dependencyFingerprint"]
    );
}

#[test]
fn context_cannot_select_a_foreign_or_ambiguous_collection() {
    let mut data = input();
    data["collections"] = json!([member("one"), member("two")]);
    let r = resolve(&data, &normalized).unwrap();
    assert!(r.get("collectionId").is_none());
    assert_eq!(r["variant"], "reduced");
    data["work"]["defaultsCollectionId"] = json!("two");
    data["requestedCollectionId"] = json!("one");
    let r = resolve(&data, &normalized).unwrap();
    assert_eq!(r["collectionId"], "two");
    assert_eq!(r["blockers"], json!(["publication_context_unavailable"]));
    data["collections"][1]["tenantId"] = json!("foreign");
    data["variants"]["reduced"]["width"] = json!(0);
    let r = resolve(&data, &normalized).unwrap();
    assert_eq!(r["watermark"]["text"], "Creator");
    assert_eq!(
        r["blockers"],
        json!([
            "publication_context_unavailable",
            "publication_image_unavailable"
        ])
    );
}

fn receipt() -> Value {
    let d = "b".repeat(64);
    json!({"confirmedAt":"2025-04-10T12:00:00Z","sourceAssetId":"source","operationId":"op","imageFingerprint":d,"sourceChecksum":d,"fileChecksum":d,
        "recipeFingerprint":d,"sizeBytes":810,"mimeType":"image/png","width":300,"height":240,"variant":"original"})
}
#[test]
fn checks_delivery_fields() {
    let mut evidence = receipt();
    validate_delivery(&evidence).unwrap();
    for (k, v) in [
        ("width", json!(0)),
        ("mimeType", json!("image/svg+xml;file")),
        ("sourceChecksum", json!("B".repeat(64))),
        ("confirmedAt", json!("never")),
        ("sizeBytes", json!(-10)),
    ] {
        let mut copy = evidence.clone();
        copy[k] = v;
        assert_eq!(validate_delivery(&copy), Err(Error::InvalidEvidence));
    }
    evidence["watermarkFingerprint"] = Value::Null;
    assert_eq!(validate_delivery(&evidence), Err(Error::InvalidEvidence));
}

#[test]
fn acceptance_is_bound_to_the_reviewed_difference_and_cannot_clear_blockers() {
    let mut state = json!({"resolution":resolve(&input(),&normalized).unwrap(),"sourceAssetId":"source","sourceChecksum":"b".repeat(64),"recipeFingerprint":"b".repeat(64)});
    let unknown = compare(&state).unwrap();
    assert_eq!(unknown["reasons"], json!(["unknown_delivery"]));
    state["acceptedDifferenceFingerprint"] = unknown["fingerprint"].clone();
    assert_eq!(compare(&state).unwrap()["accepted"], false);
    state["confirmed"] = receipt();
    let diff = compare(&state).unwrap();
    assert_eq!(diff["reasons"], json!(["variant_changed"]));
    state["acceptedDifferenceFingerprint"] = diff["fingerprint"].clone();
    assert_eq!(compare(&state).unwrap()["accepted"], true);
    state["confirmed"]["operationId"] = json!("other");
    assert_eq!(compare(&state).unwrap()["accepted"], false);
    state["resolution"]["blockers"] = json!(["publication_context_unavailable"]);
    state["acceptedDifferenceFingerprint"] = compare(&state).unwrap()["fingerprint"].clone();
    assert_eq!(compare(&state).unwrap()["accepted"], false);
}
