use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use ubeeq_content_workflows::{
    Scope,
    commands::{
        Error, References, Snapshot, State, Unit,
        save::{
            Accepted, Child, ChildPlan, Decision, Organization, Save, SavePlan, Step, WorkInput,
            resume,
        },
    },
};

const NOW: &str = "2026-02-21T02:03:04.000Z";

fn draft() -> Value {
    json!({"id":"w","tenantId":"tenant","creatorId":"c","actorId":"prior",
        "schemaVersion":1,"revision":7,"state":"draft","title":"Private draft",
        "updatedAt":NOW,"createdAt":NOW,"entry":{"intent":"new"},
        "checkpoint":"content","units":[],"objects":[],"operationIds":["first"],
        "previews":[],"review":{"id":"expired"},
        "settings":{"access":"private","discovery":false,"preview":"none",
            "previewWatermark":true,"previewMaxWidth":1600,"publishDestinations":[],
            "announce":{"mode":"draft","destinationIds":[],"delayMs":0}}})
}
fn scope() -> Scope<'static> {
    Scope::new("tenant", "c").unwrap()
}

fn photo(id: &str) -> Value {
    json!({"id":id,"operationId":format!("add-{id}"),"filename":"Private.png","media":"image",
        "role":"original","state":"ready","sourceFileId":format!("source-{id}"),"targets":[],
        "provenance":"uploaded_original"})
}

fn ready() -> Value {
    let mut row = draft();
    row["objects"] = json!([photo("original")]);
    row["arrangement"] = json!("work");
    row["arrangementConfirmed"] = json!(true);
    row
}
fn body() -> Value {
    json!({"operationId":"save","expectedRevision":7})
}
fn plan(
    row: Option<&Value>,
    receipt: Option<&Value>,
    refs: &References,
) -> Result<SavePlan, Error> {
    Save::parse("w", &body())?.plan(
        scope(),
        State {
            draft: row,
            receipt,
            ..Default::default()
        },
        refs,
        &draft()["settings"],
        NOW,
    )
}

type Receipts = BTreeMap<String, Value>;
fn accept(row: &Value) -> (Accepted, Value, Value) {
    let plan = plan(
        Some(row),
        None,
        &References {
            can_manage_collections: true,
            ..Default::default()
        },
    )
    .unwrap();
    let Decision::Accepted(parent) = plan.decision else {
        panic!("expected a ready draft")
    };
    let write = plan.update.unwrap();
    (parent, write.operation.unwrap(), write.draft)
}

fn next<'a>(parent: &'a Accepted, op: &Value, row: &'a Value, receipts: &Receipts) -> Child<'a> {
    let Step::Child(child) = parent.next(scope(), op, row, receipts, true).unwrap() else {
        panic!("expected another step")
    };
    child
}
fn input<'a>(child: &Child<'_>, occupied: &'a BTreeSet<String>) -> WorkInput<'a> {
    WorkInput{work:None,assets:&[],occupied,prefixes:&["c/originals/"],
        files:child.file_ids().unwrap().into_iter().map(|id|{
            let file=json!({"fileId":id,"creatorId":"c","uploadState":"ready","sourceKind":"image",
                "storageKey":format!("c/originals/{id}/source")});
            (id,Some(file))
        }).collect()
    }
}
fn assemble(child: Child<'_>, input: WorkInput<'_>) -> Result<ChildPlan, Error> {
    child.assemble(input, NOW, |_, _| panic!("unexpected metadata request"))
}
#[test]
fn replay_requires_a_contiguous_prefix_and_the_exact_result() {
    let mut source = ready();
    source["objects"] = json!([photo("one"), photo("two")]);
    let (parent, op, row) = accept(&source);
    let ids = parent.child_ids().unwrap();
    assert_eq!(ids.len(), 2);
    let occupied = BTreeSet::new();
    let child = next(&parent, &op, &row, &Receipts::new());
    assert_eq!(child.receipt_id(), ids[0]);
    let data = input(&child, &occupied);
    let first = assemble(child, data).unwrap();
    let prior = first.work.unwrap();
    assert_eq!(prior.work["kind"], "gallery");
    let mut receipts = Receipts::from([(ids[0].clone(), first.receipt.clone())]);
    assert_eq!(
        parent
            .next(scope(), &op, &row, &receipts, true)
            .unwrap_err()
            .status,
        503
    );
    assert!(
        parent
            .next(scope(), &op, &first.draft, &Receipts::new(), true)
            .is_err()
    );
    let current = &first.draft;
    let child = next(&parent, &op, current, &receipts);
    assert_eq!(child.receipt_id(), ids[1]);
    let assets = [prior.attachments[0].asset.clone()];
    let mut data = input(&child, &occupied);
    data.work = Some(&prior.work);
    data.assets = &assets;
    let second = assemble(child, data).unwrap();
    let work = second.work.unwrap();
    assert_eq!(work.previous_revision, Some(2));
    assert_eq!(work.work["revision"], 3);
    assert_eq!(work.attachments[0].attachment["role"], "content");
    assert_eq!(work.attachments[0].attachment["position"], 1);
    receipts.insert(ids[1].clone(), second.receipt);
    let Step::Assembled(finished) = parent
        .next(scope(), &op, &second.draft, &receipts, true)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(finished.operation_id(), "save");
    assert_eq!(finished.work_ids().len(), 2);
    assert_eq!(finished.work_ids()[0], finished.work_ids()[1]);
    assert_eq!(finished.draft(), &second.draft);
    for (path, value, status) in [
        ("/result/id", json!("wrong"), 503),
        ("/result/revision", json!(10), 503),
        ("/digest", json!("other"), 409),
        ("/createdAt", json!(""), 503),
    ] {
        let mut bad = receipts.clone();
        *bad.get_mut(&ids[0]).unwrap().pointer_mut(path).unwrap() = value;
        assert_eq!(
            parent
                .next(scope(), &op, &second.draft, &bad, true)
                .unwrap_err()
                .status,
            status
        );
    }
    receipts.remove(&ids[0]);
    assert!(parent.next(scope(), &op, &row, &receipts, true).is_err());
}
#[test]
fn scope_and_live_authority_are_checked_again_even_on_recovery() {
    let mut source = ready();
    source["arrangement"] = json!("collection");
    let (parent, op, row) = accept(&source);
    let receipts = Receipts::new();
    for scope in [
        Scope::new("other", "c").unwrap(),
        Scope::new("tenant", "other").unwrap(),
    ] {
        assert_eq!(
            parent
                .next(scope, &op, &row, &receipts, true)
                .unwrap_err()
                .status,
            404
        );
    }
    assert_eq!(
        parent
            .next(scope(), &op, &row, &receipts, false)
            .unwrap_err()
            .status,
        403
    );
    let mut done = op.clone();
    done["state"] = json!("completed");
    assert_eq!(
        parent
            .next(scope(), &done, &row, &receipts, true)
            .unwrap_err()
            .status,
        409
    );
    let mut changed = row.clone();
    changed["objects"][0]["id"] = json!("substitute");
    assert_eq!(
        parent
            .next(scope(), &op, &changed, &receipts, true)
            .unwrap_err()
            .status,
        503
    );
}
#[test]
fn every_selected_source_requires_positive_evidence_before_a_plan() {
    let mut source = ready();
    let mut support = photo("support");
    support["role"] = json!("attachment");
    source["objects"] = json!([photo("original"), support]);
    let (parent, op, row) = accept(&source);
    let occupied = BTreeSet::new();
    let child = || next(&parent, &op, &row, &Receipts::new());
    for id in ["source-original", "source-support"] {
        for (field, value) in [
            ("restricted", json!(true)),
            ("creatorId", json!("x")),
            ("tenantId", json!("y")),
            ("storageKey", json!("../other/key")),
            ("fileId", json!("substitute")),
            ("checksumSha256", json!("changed")),
        ] {
            let mut data = input(&child(), &occupied);
            data.files.get_mut(id).unwrap().as_mut().unwrap()[field] = value;
            assert_eq!(assemble(child(), data).unwrap_err().code, "content_held");
        }
        let mut data = input(&child(), &occupied);
        data.files.insert(id.into(), None);
        assert_eq!(assemble(child(), data).unwrap_err().code, "content_held");
        let mut data = input(&child(), &occupied);
        data.files.remove(id);
        assert_eq!(assemble(child(), data).unwrap_err().status, 503);
    }
    let updates = assemble(child(), input(&child(), &occupied))
        .unwrap()
        .work
        .unwrap();
    assert!(updates.attachments[0].compatibility_work.is_some());
    assert!(updates.attachments[1].compatibility_work.is_none());
}

#[test]
fn aliases_previous_attachments_and_work_revisions_are_guarded() {
    let mut source = ready();
    source["title"] = json!("Ｗｉｄｅ Ⅳ Café!");
    let (parent, op, row) = accept(&source);
    let child = || next(&parent, &op, &row, &Receipts::new());
    let mut occupied = BTreeSet::new();
    let prior = assemble(child(), input(&child(), &occupied))
        .unwrap()
        .work
        .unwrap();
    let work = &prior.work;
    let alias = work["slug"].as_str().unwrap();
    assert!(alias.starts_with("wide-iv-cafe-"));
    occupied.insert(alias.to_owned());
    assert_eq!(
        assemble(child(), input(&child(), &occupied))
            .unwrap_err()
            .code,
        "slug_conflict"
    );
    let mut assets = [prior.attachments[0].asset.clone()];
    let mut data = input(&child(), &occupied);
    data.work = Some(work);
    data.assets = &assets;
    let skipped = assemble(child(), data).unwrap().work.unwrap();
    assert_eq!(&skipped.work, work);
    assert!(skipped.attachments.is_empty());
    assets[0]["storage"]["objectKey"] = json!("changed");
    let mut data = input(&child(), &occupied);
    data.work = Some(work);
    data.assets = &assets;
    assert_eq!(assemble(child(), data).unwrap_err().code, "content_held");
    for (key, value) in [
        ("creatorId", json!("other")),
        ("tenantId", json!("else")),
        ("archivedAt", json!(NOW)),
        ("workId", json!("wrong")),
        ("status", json!("published")),
    ] {
        let mut changed = work.clone();
        changed[key] = value;
        let mut data = input(&child(), &occupied);
        data.work = Some(&changed);
        assert_eq!(
            assemble(child(), data).unwrap_err().code,
            "revision_conflict"
        );
    }
}
#[test]
fn metadata_is_bounded_by_work_identity_and_existing_safety_declarations() {
    let mut source = ready();
    source["settings"]["metadata"] = json!({"shared":{"tags":["home"]},"overrides":[]});
    let (parent, op, row) = accept(&source);
    let child = || next(&parent, &op, &row, &Receipts::new());
    let occupied = BTreeSet::new();
    let plan = child()
        .assemble(input(&child(), &occupied), NOW, |_, metadata| {
            assert_eq!(metadata["shared"]["tags"][0], "home");
            Ok(json!({"tags":["home"],"aiDisclosure":"ai-generated","contentRating":"mature"}))
        })
        .unwrap();
    let mut work = plan.work.unwrap().work;
    assert_eq!(work["revision"], 3);
    assert_eq!(work["aiDisclosure"], "ai-generated");
    assert_eq!(work["contentRating"], "mature");
    work["contentPreparationMetadata"]["fingerprint"] = json!("previous");
    for patch in [
        json!({"contentRating":"general"}),
        json!({"aiDisclosure":"none"}),
        json!({"revision":9}),
        json!({"status":"published"}),
        json!({"tags":[false]}),
        json!({"title":null}),
        json!({"creatorId":"someone-else"}),
    ] {
        let mut data = input(&child(), &occupied);
        data.work = Some(&work);
        assert_eq!(
            child()
                .assemble(data, NOW, |_, _| Ok(patch))
                .unwrap_err()
                .status,
            503
        );
    }
}
#[test]
fn changed_progress_cannot_be_appended_to_a_saved_work() {
    let mut source = ready();
    source["objects"] = json!([photo("one"), photo("two")]);
    let (parent, op, row) = accept(&source);
    let occupied = BTreeSet::new();
    let initial = next(&parent, &op, &row, &Receipts::new());
    let data = input(&initial, &occupied);
    let first = assemble(initial, data).unwrap();
    let receipts = Receipts::from([(first.receipt_id, first.receipt)]);
    let mut changed = first.work.unwrap().work;
    changed["revision"] = json!(6);
    for work in [None, Some(&changed)] {
        let child = next(&parent, &op, &first.draft, &receipts);
        let mut data = input(&child, &occupied);
        data.work = work;
        assert_eq!(assemble(child, data).unwrap_err().code, "revision_conflict");
    }
}

fn collection_step() -> (Accepted, Value, ChildPlan, References) {
    let mut row = ready();
    row["arrangement"] = json!("collection");
    row["title"] = json!("Ⅳ 世界");
    let (parent, op, draft) = accept(&row);
    let occupied = BTreeSet::new();
    let child = next(&parent, &op, &draft, &Receipts::new());
    let data = input(&child, &occupied);
    let result = assemble(child, data).unwrap();
    let profile = result.work.as_ref().unwrap().work.clone();
    let unit = Unit::Work(profile["workId"].as_str().unwrap().into());
    let refs = References {
        can_manage_collections: true,
        units: BTreeMap::from([(
            unit,
            Some(Snapshot {
                profile,
                ordered_ids: None,
            }),
        )]),
    };
    (parent, op, result, refs)
}
fn organization() -> Value {
    json!({"revision":17,"mappings":[],"observations":[],"pending":[],"workPublicationHistory":{"prior":NOW}})
}
#[test]
fn save_and_replay_bind_the_entire_original_operation() {
    let (parent, op, result, refs) = collection_step();
    let receipts = BTreeMap::from([(result.receipt_id, result.receipt)]);
    let Step::Assembled(finished) = parent
        .next(scope(), &op, &result.draft, &receipts, true)
        .unwrap()
    else {
        panic!()
    };
    let occupied = BTreeSet::new();
    let state = organization();
    let commit = finished
        .complete(
            scope(),
            &refs,
            Some(Organization {
                state: &state,
                collection: None,
                occupied: &occupied,
            }),
            NOW,
        )
        .unwrap();
    let data = commit.organization.as_ref().unwrap();
    assert_eq!(
        data["state"]["workPublicationHistory"],
        state["workPublicationHistory"]
    );
    assert_eq!(data["state"]["revision"], 18);
    assert_eq!(data["expectedRevision"], 17);
    assert_eq!(data["expectedCollectionRevision"], 0);
    assert_eq!(
        data["collection"]["coverAssetId"],
        result.work.unwrap().work["primaryAssetId"]
    );
    assert!(
        data["collection"]["slug"]
            .as_str()
            .unwrap()
            .starts_with("collection-")
    );
    assert_eq!(data["collection"]["status"], "draft");
    assert_eq!(data["collection"]["visibility"], "private");
    assert_eq!(data["members"][0]["position"], 0);
    assert_eq!(commit.operation["state"], "completed");
    assert_eq!(commit.draft["checkpoint"], "review");
    assert_eq!(commit.draft["revision"], 9);
    assert_eq!(commit.receipt["result"], commit.draft);
    assert_eq!(commit.draft["operationIds"][2], commit.receipt_id);
    let replay = |op: &Value, receipts: &Receipts, record: &Value, allowed: bool| {
        parent.replay_completion(scope(), op, receipts, record, allowed)
    };
    assert_eq!(
        replay(&commit.operation, &receipts, &commit.receipt, true).unwrap(),
        commit.response
    );
    assert!(replay(&op, &receipts, &commit.receipt, true).is_err());
    assert!(replay(&commit.operation, &Receipts::new(), &commit.receipt, true).is_err());
    assert_eq!(
        replay(&commit.operation, &receipts, &commit.receipt, false)
            .unwrap_err()
            .status,
        403
    );
    let other = Scope::new("other", "c").unwrap();
    assert_eq!(
        parent
            .replay_completion(other, &commit.operation, &receipts, &commit.receipt, true)
            .unwrap_err()
            .status,
        404
    );
    for (path, value) in [
        ("/result/id", json!("other")),
        ("/result/units/0/id", json!("other")),
        ("/result/title", json!("not saved")),
        ("/result/revision", json!(10)),
        ("/result/creatorId", json!("other")),
        ("/result/checkpoint", json!("content")),
        ("/result/operationIds/2", json!("other")),
        ("/result/units/0/revision", json!(0)),
        ("/digest", json!("wrong")),
    ] {
        let mut wrong = commit.receipt.clone();
        *wrong.pointer_mut(path).unwrap() = value;
        assert!(
            replay(&commit.operation, &receipts, &wrong, true).is_err(),
            "{path}"
        );
    }
}
#[test]
fn reject_missing_or_unavailable_completion_dependencies() {
    let (parent, op, result, mut refs) = collection_step();
    let receipts = BTreeMap::from([(result.receipt_id, result.receipt)]);
    let Step::Assembled(finished) = parent
        .next(scope(), &op, &result.draft, &receipts, true)
        .unwrap()
    else {
        panic!()
    };
    let occupied = BTreeSet::new();
    let state = organization();
    let org = || {
        Some(Organization {
            state: &state,
            collection: None,
            occupied: &occupied,
        })
    };
    assert!(finished.complete(scope(), &refs, None, NOW).is_err());
    assert_eq!(
        finished
            .complete(Scope::new("tenant", "other").unwrap(), &refs, org(), NOW)
            .unwrap_err()
            .status,
        404
    );
    refs.can_manage_collections = false;
    assert_eq!(
        finished
            .complete(scope(), &refs, org(), NOW)
            .unwrap_err()
            .status,
        403
    );
    refs.can_manage_collections = true;
    for row in [
        json!({"tenantId":"foreign","revision":2}),
        json!({"revision":-1}),
        json!({"revision":9_007_199_254_740_991_u64}),
    ] {
        assert!(
            finished
                .complete(
                    scope(),
                    &refs,
                    Some(Organization {
                        state: &row,
                        collection: None,
                        occupied: &occupied
                    }),
                    NOW
                )
                .is_err()
        );
    }
    let existing = json!({"collectionId":parent.collection_id().unwrap(),"tenantId":"other","creatorId":"c","status":"draft","revision":5});
    assert!(
        finished
            .complete(
                scope(),
                &refs,
                Some(Organization {
                    state: &state,
                    collection: Some(&existing),
                    occupied: &occupied
                }),
                NOW
            )
            .is_err()
    );
    let entry = refs.units.values_mut().next().unwrap();
    entry.as_mut().unwrap().profile["revision"] = json!(3);
    assert_eq!(
        finished
            .complete(scope(), &refs, org(), NOW)
            .unwrap_err()
            .status,
        409
    );
    *refs.units.values_mut().next().unwrap() = None;
    assert_eq!(
        finished
            .complete(scope(), &refs, org(), NOW)
            .unwrap_err()
            .status,
        404
    );
    refs.units.clear();
    assert_eq!(
        finished
            .complete(scope(), &refs, org(), NOW)
            .unwrap_err()
            .status,
        503
    );
}
#[test]
fn resume_never_guesses_between_pending_saves() {
    let (parent, op, result, _) = collection_step();
    let row = &result.draft;
    let operations = std::slice::from_ref(&op);
    assert_eq!(
        resume(scope(), "w", row, operations, true).unwrap(),
        Some(body())
    );
    assert_eq!(resume(scope(), "w", row, &[], true).unwrap(), None);
    assert_eq!(
        resume(scope(), "w", parent.snapshot(), operations, true).unwrap(),
        None
    );
    assert_eq!(
        resume(scope(), "w", row, operations, false)
            .unwrap_err()
            .status,
        403
    );
    assert!(resume(scope(), "w", row, &[op.clone(), op.clone()], true).is_err());
    assert!(resume(scope(), "other", row, operations, true).is_err());
    let mut other = op.clone();
    other["draft"]["tenantId"] = json!("other");
    assert!(resume(scope(), "w", row, &[other], true).is_err());
    let mut changed = row.clone();
    changed["revision"] = json!(9);
    assert!(resume(scope(), "w", &changed, operations, true).is_err());
}
