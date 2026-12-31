use super::*;
use crate::upload::Pending;

const AT: &str = "2025-01-02T03:04:05.006Z";
const LATER: &str = "2025-01-03T03:04:05.006Z";
const SCOPE: Scope<'_> = Scope {
    instance: "site",
    cell: "cell",
    region: "here",
};
const KEY: &str =
    "upload-original:5bfa45e3508fd51dd51fa2aee7badb3a1e434227c70aec81bb9e8d88d235c075";

fn issued() -> (Value, Value, Value) {
    let (mut row, asset) = crate::upload_tests::fixture();
    let v = row["value"].as_object_mut().unwrap();
    for field in ["completedAt", "completedObject", "completion"] {
        v.remove(field);
    }
    v.insert("accounting".into(), json!({"state":"reserved","key":KEY}));
    v.insert("phase".into(), json!("issued"));
    let work = json!({"id":"work","creatorId":"owner","status":"draft","instanceId":"site","homeCellId":"cell","dataHomeRegion":"here"});
    (
        row,
        json!({"state":"completed","object":asset["storage"]}),
        work,
    )
}
fn prepared() -> Value {
    let mut row = issued().0;
    row["value"].as_object_mut().unwrap().remove("provider");
    row["value"]["phase"] = json!("prepared");
    row["value"]["accounting"]["state"] = json!("pending");
    row
}
fn start(row: &Value) -> Value {
    begin(SCOPE, row, AT).unwrap().unwrap()
}

#[test]
fn starts_once_at_the_expiry_boundary() {
    let row = issued().0;
    assert!(
        begin(SCOPE, &row, "2025-01-02T03:04:05.005Z")
            .unwrap()
            .is_none()
    );
    assert!(Closing::read(SCOPE, &row).is_err());
    let closing = start(&row);
    assert_eq!(closing["value"]["closingAt"], AT);
    assert_eq!(closing["revision"], 5);
    assert_eq!(closing["value"]["other"], row["value"]["other"]);
    assert_eq!(closing["value"]["phase"], "closing");
    assert!(begin(SCOPE, &closing, LATER).unwrap().is_none());
    assert!(Closing::read(SCOPE, &closing).unwrap().provider().is_some());
    assert!(begin(SCOPE, &row, "2025-01-02").is_err());
}

#[test]
fn never_issued_uses_original_clock_and_compatible_keys() {
    let row = start(&prepared());
    let closing = Closing::read(SCOPE, &row).unwrap();
    assert!(closing.provider().is_none());
    assert!(
        closing
            .seal(
                Some(&json!({"state":"sealed","proofId":"x","closedAt":AT})),
                LATER
            )
            .is_err()
    );
    assert!(closing.recover(&issued().1, None, LATER).is_err());
    let Sealed { upload, closure } = closing.seal(None, LATER).unwrap();
    let id = "storage-close-4da35d4ff9cd07da0a88d39ed96b9e6742624034583622cb056d905c19fc37bc";
    let proof = "fa6db801d54834d3d159e88ebd26b551ae25099b3938b10b7ce55048e35ca114";
    assert_eq!(upload["value"]["closureIntentId"], id);
    assert_eq!(upload["value"]["queueState"], "none");
    assert_eq!(
        upload["value"]["seal"],
        json!({"state":"sealed","proofId":proof,"closedAt":AT})
    );
    assert_eq!(closure["id"], id);
    assert_eq!(closure["createdAt"], LATER);
    assert_eq!(
        closure["value"]["fingerprint"],
        json!(["owner", "upload.original", KEY, 12, proof, AT]).to_string()
    );
    let input = pending_closure(SCOPE, &upload, &closure).unwrap().unwrap();
    assert_eq!(
        input,
        &json!({"creatorId":"owner","operation":"upload.original","idempotencyKey":KEY,"reservedBytes":12,"proofId":proof,"observedAt":AT})
    );
    assert!(begin(SCOPE, &upload, LATER).unwrap().is_none());
    assert!(Closing::read(SCOPE, &upload).is_err());
}

#[test]
fn closure_replay_checks_both_sides_and_scope() {
    let row = start(&prepared());
    let Sealed {
        mut upload,
        mut closure,
    } = Closing::read(SCOPE, &row).unwrap().seal(None, AT).unwrap();
    for path in [
        "/id",
        "/namespace",
        "/homeCellId",
        "/instanceId",
        "/scopeId",
        "/value/input/reservedBytes",
        "/value/fingerprint",
        "/value/state",
        "/key",
        "/dataHomeRegion",
        "/routingRevision",
    ] {
        let mut fake = closure.clone();
        *fake.pointer_mut(path).unwrap() = json!("changed");
        assert!(pending_closure(SCOPE, &upload, &fake).is_err(), "{path}");
    }
    closure["value"]["state"] = json!("closed");
    assert!(pending_closure(SCOPE, &upload, &closure).unwrap().is_none());
    upload["value"]["seal"]["closedAt"] = json!(LATER);
    assert!(pending_closure(SCOPE, &upload, &closure).is_err());
}

#[test]
fn issued_upload_requires_unambiguous_storage_proof() {
    let (initial, completed, _) = issued();
    let row = start(&initial);
    let closing = Closing::read(SCOPE, &row).unwrap();
    let seal = json!({"state":"sealed","proofId":"provider","closedAt":AT,
      "retainedFence":{"versionId":"v5","key":initial["value"]["object"]["key"],"bucket":"cell","writtenAt":AT,"scope":"private","byteLength":0}});
    assert!(closing.seal(None, LATER).is_err());
    assert!(closing.seal(Some(&completed), LATER).is_err());
    assert!(closing.recover(&seal, None, LATER).is_err());
    for (path, change) in [
        ("/proofId", json!(" ")),
        ("/proofId", json!("x".repeat(201))),
        ("/closedAt", json!("yesterday")),
        ("/retainedFence/versionId", json!("null")),
        ("/retainedFence/key", json!("elsewhere")),
        ("/retainedFence/byteLength", json!(1)),
        ("/retainedFence/scope", json!("public")),
        ("/retainedFence/writtenAt", json!(LATER)),
        ("/retainedFence/bucket", json!("wrong")),
    ] {
        let mut fake = seal.clone();
        *fake.pointer_mut(path).unwrap() = change;
        assert!(closing.seal(Some(&fake), LATER).is_err(), "{path}");
    }
    let Sealed { upload, closure } = closing.seal(Some(&seal), LATER).unwrap();
    assert_eq!(upload["value"]["seal"], seal);
    assert_eq!(
        pending_closure(SCOPE, &upload, &closure).unwrap().unwrap()["proofId"],
        "provider"
    );
}

#[test]
fn recovered_original_is_durable_before_processing() {
    let (initial, completed, work) = issued();
    let row = start(&initial);
    let closing = Closing::read(SCOPE, &row).unwrap();
    let Recovery::Completing { upload: marked } =
        closing.recover(&completed, Some(&work), LATER).unwrap()
    else {
        panic!()
    };
    let facts = json!({"byteLength":12,"checksum":"c".repeat(64)});
    assert_eq!(marked["revision"], 6);
    assert_eq!(marked["value"]["completion"], facts);
    assert_eq!(marked["value"]["phase"], "closing");
    assert!(marked["value"].get("completedObject").is_none());
    let Recovery::Completed {
        upload,
        asset,
        evidence,
        audit,
        usage,
    } = Closing::read(SCOPE, &marked)
        .unwrap()
        .recover(&completed, Some(&work), LATER)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(upload["revision"], 7);
    assert_eq!(upload["value"]["phase"], "completed");
    assert_eq!(upload["value"]["completedAt"], LATER);
    assert_eq!(upload["value"]["queueState"], "pending");
    assert_eq!(upload["value"]["usageIntentId"], usage["id"]);
    assert_eq!(
        usage["id"],
        "e2a352cb05b3762d09a8deda4608f4a2886f6d20fd5f6ebcd3c0f7d9369205fe"
    );
    assert_eq!(
        usage["value"]["input"],
        json!({"creatorId":"owner","operation":"upload.original","idempotencyKey":KEY,"storageBytesDelta":12,"observedAt":AT})
    );
    assert_eq!(
        usage["value"]["fingerprint"],
        json!(["owner", "upload.original", KEY, 0, 12, 0, AT]).to_string()
    );
    assert_eq!(asset["storage"], completed["object"]);
    assert_eq!(evidence["id"], "upload-evidence-upload-7");
    assert_eq!(evidence["payload"], facts);
    assert_eq!(audit["id"], "upload-audit-upload-7");
    assert_eq!(
        audit["payload"],
        json!({"workId":"work","uploadId":"upload-7"})
    );
    assert_eq!(audit["actorId"], "member");
    for record in [asset.clone(), audit, evidence, usage] {
        assert_eq!(record["revision"], 1);
        assert_eq!(record["createdAt"], LATER);
        assert_eq!(record["homeCellId"], "cell");
        assert_eq!(record["dataHomeAssignedAt"], AT);
    }
    assert!(
        Pending::inspect(SCOPE, &upload, &asset)
            .unwrap()
            .plan(None, LATER)
            .unwrap()
            .create
            .is_some()
    );
    assert!(begin(SCOPE, &upload, LATER).is_err());
}

#[test]
fn unavailable_work_and_conflicting_completion_keep_the_charge_without_adoption() {
    let (initial, completed, work) = issued();
    let mut row = start(&initial);
    let check = |row: &Value, w: Option<&Value>| {
        let Recovery::Retained { upload, usage } = Closing::read(SCOPE, row)
            .unwrap()
            .recover(&completed, w, LATER)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(upload["value"]["phase"], "retained");
        assert_eq!(upload["value"]["queueState"], "none");
        assert_eq!(upload["value"]["seal"], completed);
        assert_eq!(upload["value"]["completedObject"], completed["object"]);
        assert_eq!(upload["value"]["usageIntentId"], usage["id"]);
        assert_eq!(
            upload["value"].get("completion"),
            row["value"].get("completion")
        );
        assert_eq!(usage["value"]["input"]["storageBytesDelta"], 12);
        assert_eq!(usage["value"]["input"]["observedAt"], AT);
        assert!(Closing::read(SCOPE, &upload).is_err());
    };
    check(&row, None);
    for field in [
        "id",
        "creatorId",
        "instanceId",
        "status",
        "homeCellId",
        "dataHomeRegion",
    ] {
        let mut changed = work.clone();
        changed[field] = json!("deleted");
        check(&row, Some(&changed));
    }
    row["value"]["completion"] = json!({"checksum":"a".repeat(64),"byteLength":12});
    check(&row, Some(&work));
}

#[test]
fn wrong_or_ambiguous_original_never_releases_quota() {
    let (initial, completed, work) = issued();
    let row = start(&initial);
    let closing = Closing::read(SCOPE, &row).unwrap();
    for (path, change) in [
        ("/object/versionId", json!("null")),
        ("/object/key", json!("x")),
        ("/object/scope", json!("public")),
        ("/object/byteLength", json!(10)),
        ("/object/checksum", json!("broken")),
        ("/object/contentType", json!("text/plain")),
        ("/object/bucket", json!("foreign")),
        ("/object/writtenAt", Value::Null),
        ("/state", json!("pending")),
    ] {
        let mut fake = completed.clone();
        *fake.pointer_mut(path).unwrap() = change;
        assert!(
            closing.recover(&fake, Some(&work), LATER).is_err(),
            "{path}"
        );
    }
    let mut ambiguous = completed;
    ambiguous["proofId"] = json!("conflict");
    assert!(closing.recover(&ambiguous, None, LATER).is_err());
}

#[test]
fn damaged_claims_cannot_authorize_storage() {
    let row = issued().0;
    for path in [
        "/scopeId",
        "/key",
        "/id",
        "/instanceId",
        "/homeCellId",
        "/dataHomeRegion",
        "/revision",
        "/value/accounting/key",
        "/value/accounting/state",
        "/value/provider/object/key",
        "/value/provider/expiresAt",
        "/value/workId",
        "/value/assetId",
        "/value/object/byteLength",
        "/value/requestHash",
        "/value/queueState",
        "/value/phase",
    ] {
        let mut fake = row.clone();
        *fake.pointer_mut(path).unwrap() = json!("xxx");
        assert!(begin(SCOPE, &fake, LATER).is_err(), "{path}");
    }
    let mut fake = row;
    fake["value"].as_object_mut().unwrap().remove("accounting");
    assert!(begin(SCOPE, &fake, LATER).is_err());
    let mut fake = start(&prepared());
    fake["value"]["completion"] = json!({"checksum":"c".repeat(64),"byteLength":12});
    assert!(Closing::read(SCOPE, &fake).is_err());
}
