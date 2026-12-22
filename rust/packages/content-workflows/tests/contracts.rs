use serde_json::{Value, json};
use ubeeq_content_workflows::{ReadError, Scope};

fn scope() -> Scope<'static> {
    Scope::new("home", "id").unwrap()
}
fn settings() -> Value {
    json!({"access":"private","discovery":false,"preview":"none","previewWatermark":true,"previewMaxWidth":1600,
 "publishDestinations":[{"destination":"blog","connectionId":"link","targetId":"first","representation":"preview","required":true}],
 "announce":{"mode":"after_publication","destinationIds":["target"],"delayMs":0,"followUpDelayMs":86400000}})
}
fn row() -> Value {
    json!({"schemaVersion":1,"id":"A","tenantId":"home","creatorId":"id","revision":1,"actorId":"owner","operationIds":["claim"],"title":"day",
 "entry":{"intent":"new"},"units":[],"previews":[],"updatedAt":"2026-01-01T00:00:00.000Z","checkpoint":"content","state":"draft","objects":[],"settings":settings()})
}
fn preset() -> Value {
    json!({"schemaVersion":1,"id":"album","creatorId":"id","revision":1,"name":"Album","archived":false,"isDefault":true,"applicability":{"media":"image","arrangement":"work"},"settings":settings()})
}
#[test]
fn each_partition_requires_a_creator_and_tenant() {
    assert!(Scope::new("", "id").is_err());
    assert!(Scope::new("home", " ").is_err());
    for key in ["creatorId", "tenantId"] {
        let mut other = row();
        other[key] = json!("other");
        assert_eq!(scope().workflow("A", &other), Err(ReadError::NotFound));
        assert_eq!(
            scope().workflows(std::slice::from_ref(&other)).unwrap(),
            json!({"items":[]})
        );
        other["state"] = json!("cancelled");
        assert_eq!(scope().export(&[other], &[]), Err(ReadError::InvalidRecord));
        let mut p = preset();
        p[key] = json!("other");
        assert_eq!(
            scope().presets(std::slice::from_ref(&p), Some("absent")),
            Err(ReadError::InvalidRecord)
        );
        assert_eq!(scope().export(&[], &[p]), Err(ReadError::InvalidRecord));
    }
    assert_eq!(
        scope().workflow("another", &row()),
        Err(ReadError::NotFound)
    );
}
#[test]
fn summary_excludes_private_storage_and_command_fields() {
    let mut r = row();
    r["storageKey"] = json!("secret");
    r["entry"]["target"] = json!({"kind":"work","id":"w","revision":3,"credential":"secret"});
    r["units"] = json!([r["entry"]["target"]]);
    let list = scope().workflows(std::slice::from_ref(&r)).unwrap();
    let item = &list["items"][0];
    assert_eq!(item.as_object().unwrap().len(), 8);
    assert_eq!(
        item["entry"]["target"],
        json!({"kind":"work","id":"w","revision":3})
    );
    assert!(!list.to_string().contains("secret"));
    let detail = scope().workflow("A", &r).unwrap();
    assert!(!detail.to_string().contains("secret"));
    assert_eq!(
        detail["inference"],
        json!({"arrangement":"work","primaryCount":0,"needsChoice":false})
    );
}
#[test]
fn equal_times_are_stable_and_cancelled_rows_are_only_available_by_id() {
    let mut second = row();
    second["id"] = json!("B");
    let mut cancelled = row();
    cancelled["state"] = json!("cancelled");
    let list = scope()
        .workflows(&[second, row(), cancelled.clone()])
        .unwrap();
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["items"][0]["id"], "B");
    assert_eq!(
        scope().workflow("A", &cancelled).unwrap()["draft"]["state"],
        "cancelled"
    );
    assert_eq!(
        scope().export(&[cancelled], &[]).unwrap()["drafts"],
        json!([])
    );
}
#[test]
fn old_presets_keep_their_history_but_never_gain_a_new_offer_or_default() {
    let mut p = preset();
    p["settings"]["offerId"] = json!("old");
    let mut next = p.clone();
    next["revision"] = json!(14);
    next["archived"] = json!(true);
    let rows = [p, next];
    let history = scope().presets(&rows, Some("album")).unwrap();
    assert_eq!(history["items"][0]["revision"], 14);
    assert!(history["items"][0]["settings"].get("offerId").is_none());
    let a = scope().export(&[], &rows).unwrap();
    assert_eq!(a["presets"][0]["revision"], 1);
    assert_eq!(a["presets"][0]["isDefault"], false);
    assert_eq!(a["presets"][1]["archived"], true);
    assert_eq!(rows[0]["isDefault"], true);
}
#[test]
fn export_detaches_reviews_followups_and_account_choices() {
    let mut r = row();
    r["review"] = json!({"id":"r","targets":[],"blockers":[]});
    r["settings"]["metadata"] = json!({"shared":{"matureClassification":["topic"]},"overrides":[{"destination":"blog","targetIds":["a"],"values":{}},{"destination":"site","values":{}}]});
    r["settings"]["announce"]["followUp"] = json!({"destinationIds":["next"]});
    r["settings"]["announce"]["template"] =
        json!({"blocks":[],"destinationOverrides":{"target":[]}, "destinationCustomizations":{}});
    r["settings"]["announce"]["timing"] =
        json!({"mode":"at_time","civilTime":{"timeZone":"Etc/UTC"}});
    let a = scope().export(std::slice::from_ref(&r), &[]).unwrap();
    let d = &a["drafts"][0];
    assert_eq!(a["destinationBindingsRequireReview"], true);
    assert_eq!(d["actorId"], "restore-required");
    assert_eq!(d["operationIds"], json!([]));
    assert!(d.get("review").is_none());
    let announce = &d["settings"]["announce"];
    assert_eq!(
        announce,
        &json!({"mode":"draft","delayMs":0,"destinationIds":[],"timing":{"mode":"after_publication","timeZone":"Etc/UTC"},"template":{"blocks":[]}})
    );
    assert_eq!(
        d["settings"]["metadata"]["overrides"],
        json!([{"destination":"site","values":{}}])
    );
    assert_eq!(
        d["settings"]["publishDestinations"][0],
        json!({"destination":"blog","representation":"preview","required":true})
    );
    assert!(r["review"].is_object());
}
#[test]
fn nested_credential_and_unsupported_schema_stop_the_read() {
    let mut r = row();
    r["objects"] = json!([{"id":"photo","role":"original","filename":"sky","body":[{"payload":{"access_token":"private"}}]}]);
    assert_eq!(scope().workflow("A", &r), Err(ReadError::InvalidRecord));
    assert_eq!(scope().export(&[r], &[]), Err(ReadError::InvalidRecord));
    let mut p = preset();
    p["settings"]["announce"]["template"] = json!({"blocks":[{"accessToken":"private"}]});
    assert_eq!(scope().presets(&[p], None), Err(ReadError::InvalidRecord));
    let mut r = row();
    r["schemaVersion"] = json!(2);
    assert_eq!(scope().workflows(&[r]), Err(ReadError::InvalidRecord));
}
#[test]
fn omitted_historical_fields_remain_absent_and_malformed_values_still_fail() {
    let mut r = row();
    let fields = ["title", "checkpoint"];
    for key in fields {
        r.as_object_mut().unwrap().remove(key);
    }
    let draft = scope().workflow("A", &r).unwrap();
    let list = scope().workflows(std::slice::from_ref(&r)).unwrap();
    let export = scope().export(std::slice::from_ref(&r), &[]).unwrap();
    for key in fields {
        for view in [&draft["draft"], &list["items"][0], &export["drafts"][0]] {
            assert!(view.get(key).is_none());
        }
        for invalid in [Value::Null, json!(false), json!(1), json!({}), json!([])] {
            let mut v = r.clone();
            v[key] = invalid;
            assert_eq!(scope().workflow("A", &v), Err(ReadError::InvalidRecord));
            assert_eq!(
                scope().workflows(std::slice::from_ref(&v)),
                Err(ReadError::InvalidRecord)
            );
            assert_eq!(scope().export(&[v], &[]), Err(ReadError::InvalidRecord));
        }
    }
}
#[test]
fn pair_suggestions_preserve_duplicates_by_id_and_exclude_the_object_itself() {
    let mut r = row();
    r["objects"] = json!([
 {"id":"one","role":"original","filename":"CAMERA-full.tif"},
 {"id":"two","role":"original","filename":"Camera-THUMBNAIL1.png"},
 {"id":"cover","role":"cover","filename":"camera.jpg"},
 {"id":"three","role":"original","filename":"camera.jpg"}]);
    let v = scope().workflow("A", &r).unwrap();
    assert_eq!(
        v["pairSuggestions"],
        json!([{"objectId":"two","candidateIds":["one","three"]}])
    );
    assert_eq!(v["inference"]["needsChoice"], true);
}
