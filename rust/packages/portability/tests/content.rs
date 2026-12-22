use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use ubeeq_portability::{Error, Export, Limits, Resource::*, Target, parse, parse_with_limits};

fn example() -> Value {
    json!({"schema":ubeeq_portability::SCHEMA,"schemaVersion":1,"source":{"product":"demo","tenantId":"t"},"creator":{"id":"a"},"generatedAt":"2026-06-20T00:00:00.000Z",
       "works":[{"work":{"tenantId":"t","creatorId":"a","workId":"w","slug":"here","slugHistory":["old","old"],"body":[{"type":"section","blocks":[{"type":"image","mediaId":"p"}]}]},
       "assets":[{"tenantId":"t","creatorId":"a","assetId":"p","attachment":{"position":0,"workId":"w","assetId":"p"}}]}],
       "collections":[{"collection":{"tenantId":"t","creatorId":"a","collectionId":"c","slug":"here","coverAssetId":"p"},"works":[{"workId":"w","position":2}]}],
       "integrationAccounts":[{"id":"i","hasAccessToken":true}]})
}
fn read(data: &Value) -> Result<ubeeq_portability::Parsed, Error> {
    parse(data.to_string().as_bytes(), |_| false)
}
#[test]
fn assembly_sanitizes_each_account_and_validates_the_graph() {
    let mut input = example();
    let mut links = input["collections"].take();
    links[0]["works"]
        .as_array_mut()
        .unwrap()
        .push(json!({"workId":"missing","position":1}));
    input["integrationAccounts"][0]["private"] = json!([{"refreshToken":"fixture"}]);
    let export = Export {
        generated_at: input["generatedAt"].as_str().unwrap(),
        product: "demo",
        tenant: "t",
        creator: &input["creator"],
        works: input["works"].as_array().unwrap(),
        collections: links.as_array().unwrap(),
        accounts: input["integrationAccounts"].as_array().unwrap(),
        retained: None,
        files: None,
        preparations: None,
    };
    assert!(matches!(
        export.assemble(|a| Ok(a.clone()), |_| false),
        Err(Error::Credentials)
    ));
    let clean = export
        .assemble(
            |a| Ok(json!({"id":a["id"],"hasAccessToken":true})),
            |_| false,
        )
        .unwrap();
    assert_eq!(clean.into_manifest(), example());
    assert_eq!(
        input["integrationAccounts"][0]["private"][0]["refreshToken"],
        "fixture"
    );
}
#[test]
fn body_budget_and_invisible_unknown_blocks() {
    let mut v = example();
    v["works"][0]["work"]["body"] =
        json!([{"type":"unsupported","children":[{"type":"image","assetId":"absent"}]}]);
    assert!(read(&v).is_ok());
    v["works"][0]["work"]["body"][0]["type"] = json!("section");
    assert!(matches!(read(&v), Err(Error::Relationship)));
    v["works"][0]["work"]["body"] = json!([{"type":"unsupported","ignored":vec![0;10000]}]);
    assert!(matches!(read(&v), Err(Error::Budget)));
    assert!(matches!(
        parse_with_limits(
            b"{}",
            Limits {
                bytes: 1,
                ..Limits::default()
            },
            |_| false
        ),
        Err(Error::Budget)
    ));
}
#[test]
fn shared_assets_must_agree_except_for_the_attachment() {
    let mut v = example();
    let mut second = v["works"][0].clone();
    second["work"]["workId"] = json!("q");
    second["assets"][0]["attachment"] = json!({"workId":"q","position":4,"assetId":"p"});
    v["works"].as_array_mut().unwrap().push(second);
    assert_eq!(read(&v).unwrap().counts()["assets"], 1);
    v["works"][1]["assets"][0]["label"] = Value::Null;
    assert!(matches!(read(&v), Err(Error::Relationship)));
}
#[test]
fn require_inventory_across_owners_and_preserve_conflict_order() {
    let mut v = example();
    v["works"][0]["publications"] = json!([{"id":"ext","workId":"w"}]);
    let p = read(&v).unwrap();
    let mut target = Target {
        tenant: "destination",
        creator: "b",
        existing: BTreeMap::from([
            (Work, BTreeSet::from(["w"])),
            (Collection, Default::default()),
            (Asset, Default::default()),
        ]),
    };
    assert_eq!(p.plan(&target), Err(Error::MissingInventory));
    target.existing.insert(Publication, BTreeSet::from(["ext"]));
    assert_eq!(p.plan(&target), Err(Error::MissingInventory));
    target
        .existing
        .insert(IntegrationAccount, Default::default());
    let plan = p.plan(&target).unwrap();
    assert_eq!(
        plan["conflicts"],
        json!([{"resource":"work","id":"w","reason":"id_exists"},{"resource":"publication","id":"ext","reason":"id_exists"}])
    );
    assert_eq!(plan["executionAuthorized"], false);
    assert_eq!(plan["assetsRequiringVerification"], json!(["p"]));
}
#[test]
fn aliases_are_bounded_and_scoped_by_resource() {
    let p = read(&example()).unwrap();
    assert_eq!(p.slugs(2), Err(Error::SlugLimit));
    assert_eq!(p.slugs(3).unwrap().len(), 3);
    assert_eq!(
        p.slug_conflicts(3, &BTreeSet::from([(Collection, "here")]))
            .unwrap(),
        vec![json!({"resource":"collection","id":"c","slug":"here","reason":"slug_exists"})]
    );
}
#[test]
fn no_scope_mismatch_or_secret_in_arrays() {
    for key in [
        "accessToken",
        "refreshToken",
        "password",
        "clientSecret",
        "credentialReference",
        "credentials",
    ] {
        let mut v = example();
        v["integrationAccounts"][0]["nested"] = json!([{"child":{(key):null}}]);
        assert!(matches!(read(&v), Err(Error::Credentials)));
    }
    let mut v = example();
    v["creator"]["tenantId"] = json!("other");
    assert!(matches!(read(&v), Err(Error::ForeignRecord)));
}
#[test]
fn recheck_all_preparation_references_and_host_veto() {
    let mut v = example();
    v["contentPreparations"] = json!({"schemaVersion":1,"destinationBindingsRequireReview":true,"presets":[],"drafts":[
     {"id":"draft","state":"draft","entry":{},"schemaVersion":1,"revision":1,"creatorId":"a","tenantId":"t","objects":[],"previews":[],"units":[{"id":"w","kind":"work"}],
     "settings":{"access":"private","discovery":false,"preview":"none","previewWatermark":true,"previewMaxWidth":640,"publishDestinations":[],"announce":{"mode":"draft","destinationIds":[],"delayMs":0}}}
    ]});
    let load = |v: &Value| parse(v.to_string().as_bytes(), |_| true);
    assert!(matches!(read(&v), Err(Error::Preparation)));
    assert!(load(&v).is_ok());
    v["contentPreparations"]["drafts"][0]["hierarchy"] =
        json!({"children":[{"kind":"collection","id":"other"}]});
    assert!(matches!(load(&v), Err(Error::Preparation)));
}
#[test]
fn restore_identity_binds_target_and_remapping() {
    let p = read(&example()).unwrap();
    let target = json!({"tenantId":"to","creatorId":"b","restoreId":"r:1"});
    let f = p.restore_fingerprint(&target, &json!([])).unwrap();
    assert_eq!(f.len(), 64);
    assert_ne!(
        f,
        p.restore_fingerprint(&target, &json!(["new-id"])).unwrap()
    );
    assert_ne!(
        f,
        p.restore_fingerprint(
            &json!({"tenantId":"to","creatorId":"b","restoreId":"r:2"}),
            &json!([])
        )
        .unwrap()
    );
    assert_eq!(
        p.restore_fingerprint(
            &json!({"tenantId":"to","creatorId":"b","restoreId":"invalid/path"}),
            &json!([])
        ),
        Err(Error::InvalidTarget)
    );
}
