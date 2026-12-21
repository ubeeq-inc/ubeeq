use serde_json::{Value, json};
use ubeeq_content_workflows::{
    Scope,
    commands::{Error, Plan, begin::*},
};
fn scope() -> Scope<'static> {
    Scope::new("tenant", "c").unwrap()
}
fn defaults() -> Value {
    json!({"access":"private","discovery":false,"preview":"none",
 "previewWatermark":true,"previewMaxWidth":1600,"publishDestinations":[],
 "announce":{"mode":"draft","destinationIds":[],"delayMs":0}})
}
fn request() -> Value {
    json!({"operationId":"client","entry":{"intent":"new"}})
}
fn start(settings: &Value) -> Start<'_> {
    Start {
        draft_id: "next",
        now: "2026-02-01T00:00:00.000Z",
        default_settings: settings,
        previous: &[],
        creator_initial: None,
        subject: None,
    }
}
fn fresh(body: &Value, seed: Start<'_>) -> Result<Plan, Error> {
    Begin::parse("editor", body)?.plan(scope(), true, None, Some(seed))
}
fn status(result: Result<Plan, Error>) -> u16 {
    result.expect_err("must reject").status
}
#[test]
fn replay_is_authorized_and_bound_to_actor_scope_operation_and_result() {
    let body = json!({"operationId":"client","entry":{"intent":"collection"}});
    let cmd = Begin::parse("editor", &body).unwrap();
    let update = fresh(&body, start(&defaults())).unwrap().update.unwrap();
    let receipt = &update.receipt;
    assert_eq!(cmd.operation_id(), "client");
    assert_eq!(
        cmd.plan(scope(), true, Some(receipt), None)
            .unwrap()
            .response,
        update.draft
    );
    assert!(
        cmd.plan(scope(), true, Some(receipt), None)
            .unwrap()
            .update
            .is_none()
    );
    assert_eq!(status(cmd.plan(scope(), false, Some(receipt), None)), 403);
    assert_eq!(
        status(cmd.plan(
            Scope::new("tenant", "other").unwrap(),
            true,
            Some(receipt),
            None
        )),
        503
    );
    assert_eq!(
        status(
            Begin::parse("other", &body)
                .unwrap()
                .plan(scope(), true, Some(receipt), None)
        ),
        409
    );
    assert_eq!(Begin::parse(" ", &body).unwrap_err().status, 401);
    for (key, bad) in [
        ("actorId", json!("other")),
        ("schemaVersion", json!(2)),
        ("operationIds", json!(["else"])),
        ("tenantId", json!("else")),
        ("revision", json!(2)),
        ("state", json!("completed")),
        ("extra", json!("secret")),
        ("changes", json!({"id":"unexpected"})),
    ] {
        let mut changed = receipt.clone();
        changed["result"][key] = bad;
        assert_eq!(status(cmd.plan(scope(), true, Some(&changed), None)), 503);
    }
}
#[test]
fn reject_ambiguous_entry_and_missing_source() {
    let settings = defaults();
    for entry in [
        json!({"intent":"new","actorId":"other"}),
        json!({"intent":"new","target":null}),
        json!({"intent":"work","target":{"id":"w","kind":"work","revision":1,"creatorId":"else"}}),
    ] {
        assert_eq!(
            status(fresh(
                &json!({"entry":entry,"operationId":"ok"}),
                start(&settings)
            )),
            400
        );
    }
    let body = json!({"operationId":"client","entry":{"intent":"add","target":{"id":"w","kind":"work","revision":1}}});
    assert_eq!(status(fresh(&body, start(&settings))), 503);
    assert_eq!(
        status(fresh(
            &body,
            Start {
                subject: Some(Subject::Missing),
                ..start(&settings)
            }
        )),
        404
    );
    assert_eq!(status(fresh(&request(), start(&json!("bad")))), 503);
}
#[test]
fn bound_work_scope_and_order_before_saving() {
    let settings = defaults();
    let body = json!({"operationId":"client","entry":{"intent":"preview","target":{"id":"w","kind":"work","revision":1.0}}});
    let profile = json!({"tenantId":"tenant","creatorId":"c","workId":"w","revision":1});
    let plan = |assets: &[Value], previous: &[Value]| {
        fresh(
            &body,
            Start {
                subject: Some(Subject::Work(Work {
                    profile: &profile,
                    assets,
                    discovery_opted_in: true,
                })),
                previous,
                ..start(&settings)
            },
        )
    };
    let asset = json!({"assetId":"image","attachment":{"workId":"w","caption":"Hi"}});
    let update = plan(std::slice::from_ref(&asset), &[])
        .unwrap()
        .update
        .unwrap();
    let cmd = Begin::parse("editor", &body).unwrap();
    let replay = |r: &Value| cmd.plan(scope(), false, Some(r), None);
    assert_eq!(replay(&update.receipt).unwrap().response, update.draft);
    let mut wrong = update.receipt;
    wrong["result"]["changes"]["target"]["id"] = json!("other");
    assert_eq!(status(replay(&wrong)), 503);
    assert_eq!(status(plan(&[asset.clone(), asset.clone()], &[])), 503);
    for bad in [
        json!({"workId":"other"}),
        json!({"creatorId":"other"}),
        json!({"tenantId":"other"}),
        json!({"assetId":"other"}),
        Value::Null,
    ] {
        let mut changed = asset.clone();
        changed["attachment"] = bad;
        assert_eq!(status(plan(&[changed], &[])), 503);
    }
    let mut other = update.draft;
    other["id"] = json!("prior");
    other["tenantId"] = json!("other");
    assert_eq!(status(plan(&[], &[other])), 503);
    let mut huge = asset;
    huge["attachment"]["caption"] = json!("🐈".repeat(46000));
    assert_eq!(status(plan(&[huge], &[])), 400);
}
#[test]
fn collection_catalogue_and_nested_members_stay_in_scope() {
    let settings = defaults();
    let body = json!({"operationId":"client","entry":{"intent":"announce","target":{"id":"book","kind":"collection","revision":0}}});
    let profile =
        json!({"tenantId":"tenant","creatorId":"c","collectionId":"book","type":"collection"});
    let plan = |members: &[Value], catalogue: &[Value]| {
        fresh(
            &body,
            Start {
                subject: Some(Subject::Collection(Collection {
                    profile: &profile,
                    ordered_ids: &[],
                    members,
                    catalogue,
                    initial: None,
                })),
                ..start(&settings)
            },
        )
    };
    let good = plan(&[], &[]).unwrap().update.unwrap();
    let cmd = Begin::parse("editor", &body).unwrap();
    assert_eq!(
        status(cmd.plan(scope(), false, Some(&good.receipt), None)),
        403
    );
    assert_eq!(
        status(plan(
            &[json!({"tenantId":"tenant","creatorId":"other","workId":"w"})],
            &[]
        )),
        503
    );
    assert_eq!(
        status(plan(
            &[],
            &[json!({"tenantId":"other","creatorId":"c","collectionId":"foreign"})]
        )),
        503
    );
    assert_eq!(status(plan(&[], &[profile.clone(), profile.clone()])), 503);
}
#[test]
fn media_descriptions_reject_missing_text_malformed_templates_and_unsafe_ids() {
    let plan = |media: Value| {
        let mut settings = defaults();
        settings["announce"]["media"] = media;
        fresh(&request(), start(&settings))
    };
    assert!(plan(json!({"mode":"cover","altText":"{{creator.name}}","caption":"{{release.label}} — {{collection.title}}"})).is_ok());
    for bad in [
        json!({"mode":"cover"}),
        json!({"mode":"cover","altText":"OK","caption":false}),
        json!({"mode":"cover","altText":"{{broken"}),
        json!({"mode":"cover","altText":"{{untrusted}}"}),
        json!({"mode":"managed_previews","assets":[{"assetId":"a"}]}),
        json!({"mode":"managed_previews","assets":[{"assetId":" a","altText":"A"}]}),
    ] {
        let e = plan(bad).unwrap_err();
        assert_eq!(e.status, 400);
        assert!(!e.message.contains("untrusted"));
    }
}
