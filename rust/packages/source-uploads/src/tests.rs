//! Stateful offline repository and exact-version adapter. Crashes preserve
//! the journal and proof but discard every in-flight Rust future.
use super::*;
use std::cell::{Cell, RefCell};

fn scope() -> Scope<'static> {
    Scope {
        instance: "instance",
        tenant: "t",
        cell: "cell",
        region: "region",
        creator: "creator",
        bucket: "private-originals",
    }
}
fn journal(file: &str, phase: &str) -> Value {
    let scope = scope();
    let object = json!({"bucket":scope.bucket,"key":scope.object_key(file).unwrap(),"contentType":"text/plain","byteLength":5,"checksum":digest(b"facts"),"scope":"private"});
    let mut value = json!({"schemaVersion":1,"creatorId":scope.creator,"fileId":file,"actorId":"creator-user","createdAt":iso(0).unwrap(),
        "expiresAt":iso(5_000).unwrap(),"phase":phase,"reservation":"reserved","requestHash":evidence(&json!([file,scope.creator,"creator-user",object])),"object":object});
    if phase != "prepared" {
        value["provider"] =
            json!({"uploadId":"ticket","object":object,"expiresAt":iso(5_000).unwrap()});
    }
    if phase == "closing" {
        value["closingAt"] = json!(iso(10).unwrap())
    }
    if matches!(phase, "completed" | "retained") {
        value["usageIntentId"] = json!("positive");
        value["completedObject"] = receipt(&object);
    }
    json!({"id":scope.journal_id(file).unwrap(),"revision":1,"namespace":NS,"instanceId":scope.instance,"homeCellId":scope.cell,
        "dataHomeRegion":scope.region,"scopeId":scope.creator,"key":file,"value":value})
}
fn receipt(object: &Value) -> Value {
    let mut result = object.clone();
    result["versionId"] = json!("immutable");
    result["writtenAt"] = json!(iso(11).unwrap());
    result
}
fn source(id: &str) -> Value {
    json!({"fileId":id,"creatorId":"creator","mimeType":"text/plain","sizeBytes":5,"revision":2,
        "storageKey":scope().object_key(id).unwrap(),"uploadState":"cancelled","downloadable":false,
        "cancellation":{"requestedByUserId":"editor","requestedAt":iso(20).unwrap()}})
}
fn absence(target: &Removal) -> Value {
    json!({"schemaVersion":1,"state":"absent","targetFingerprint":target.fingerprint(),"proofId":digest(b"proof"),
         "observedAt":iso(100).unwrap(),"fence":{"kind":"local-upload-seal","uploadId":"ticket",
         "proofId":digest(b"fence"),"closedAt":iso(98).unwrap()}})
}

struct Local {
    row: RefCell<Value>,
    file: RefCell<Value>,
    failure: Cell<&'static str>,
    calls: RefCell<Vec<&'static str>>,
    positives: RefCell<Vec<Value>>,
    negatives: RefCell<Vec<Value>>,
    physical: Cell<bool>,
    proof: RefCell<Option<Value>>,
    audit: RefCell<Vec<Value>>,
    cursor: RefCell<Option<Value>>,
}
impl Local {
    fn new(phase: &str) -> Self {
        Self {
            row: RefCell::new(journal("file", phase)),
            file: RefCell::new(source("file")),
            failure: Cell::new(""),
            calls: RefCell::default(),
            positives: RefCell::default(),
            negatives: RefCell::default(),
            physical: Cell::new(matches!(phase, "completed" | "retained")),
            proof: RefCell::default(),
            audit: RefCell::default(),
            cursor: RefCell::default(),
        }
    }
    fn record(&self, name: &'static str) -> Result<()> {
        self.calls.borrow_mut().push(name);
        if self.failure.get() == name {
            self.failure.set("");
            return Err(Error::Uncertain);
        }
        Ok(())
    }
    fn update(&self, expected: &Session<'_>, value: Value) -> Result<()> {
        let mut row = self.row.borrow_mut();
        if *row != *expected.record() {
            return Err(Error::Conflict);
        }
        row["value"] = value;
        row["revision"] = json!(row["revision"].as_u64().unwrap() + 1);
        Ok(())
    }
}
impl UploadStore for Local {
    async fn upload(&self, s: Scope<'_>, id: &str) -> Result<Option<Value>> {
        assert_eq!(s, scope());
        Ok((self.row.borrow()["id"] == id).then(|| self.row.borrow().clone()))
    }
    async fn file(&self, s: Scope<'_>, file: &str) -> Result<Option<Value>> {
        assert_eq!(s, scope());
        Ok((self.file.borrow()["fileId"] == file).then(|| self.file.borrow().clone()))
    }
    async fn replace(
        &self,
        expected: &Session<'_>,
        value: &Value,
        source: Option<&Value>,
    ) -> Result<()> {
        if source.is_some_and(|f| *f != *self.file.borrow()) {
            return Err(Error::Conflict);
        }
        let stage = if source.is_some() {
            "intent"
        } else if value["removal"]["accountedAt"].is_string() {
            "accounted"
        } else if value["removal"]["proof"].is_object() {
            "proof"
        } else {
            "closing"
        };
        self.record("before-write")?;
        self.update(expected, value.clone())?;
        if stage == "intent" && self.failure.get() == "changed" {
            self.file.borrow_mut()["cancellation"]["requestedByUserId"] = json!("replacement")
        }
        if stage == "proof" && self.failure.get() == "torn" {
            self.row.borrow_mut()["value"]["removal"]["cancellation"]["requestedByUserId"] =
                json!("replacement");
        }
        self.record(stage)
    }
    async fn complete(&self, expected: &Session<'_>, obj: &Value) -> Result<()> {
        let mut next = expected.value().clone();
        next["completedObject"] = obj.clone();
        next["phase"] = json!("retained");
        next["usageIntentId"] = json!("positive");
        self.update(expected, next)?;
        self.record("receipt")
    }
    async fn closed(&self, expected: &Session<'_>, seal: &Value) -> Result<()> {
        let mut next = expected.value().clone();
        next["phase"] = json!("sealed");
        next["seal"] = seal.clone();
        next["closureIntentId"] = json!("closure");
        self.update(expected, next)?;
        self.record("closure")
    }
    async fn settle(&self, expected: &Session<'_>, input: &Value) -> Result<()> {
        if self.failure.get() == "pending" {
            return Err(Error::AccountingPending);
        }
        self.record("settle")?;
        assert_eq!(input["idempotencyKey"], expected.accounting_key());
        if !self.positives.borrow().contains(input) {
            self.positives.borrow_mut().push(input.clone());
        }
        self.record("settled")
    }
    async fn settle_removal(&self, expected: &Session<'_>, input: &Value) -> Result<()> {
        assert!(self.proof.borrow().is_some() && !self.physical.get());
        assert_eq!(input["originalIdempotencyKey"], expected.accounting_key());
        assert_eq!(input["storageBytesRemoved"], 5);
        assert_eq!(
            input["proofId"],
            expected.value()["removal"]["proof"]["proofId"]
        );
        self.record("negative")?;
        if !self.negatives.borrow().contains(input) {
            self.negatives.borrow_mut().push(input.clone());
        }
        self.record("debited")
    }
}

impl Originals for Local {
    async fn recover_completion(&self, session: &Session<'_>) -> Result<Option<Value>> {
        self.record("observe")?;
        Ok(self
            .physical
            .get()
            .then(|| receipt(&session.value()["object"])))
    }
    async fn seal(&self, session: &Session<'_>) -> Result<Seal> {
        assert_eq!(session.phase(), Phase::Closing);
        self.record("seal")?;
        if self.physical.get() {
            return Ok(Seal::Completed(receipt(&session.value()["object"])));
        }
        Ok(Seal::Sealed(
            json!({"state":"sealed","proofId":digest(b"fence"),"closedAt":iso(90)?}),
        ))
    }
    async fn remove_owned(&self, target: &Removal) -> Result<Value> {
        let row = self.row.borrow();
        assert_eq!(self.positives.borrow().len(), 1);
        assert_eq!(target.request(), &row["value"]["removal"]["request"]);
        assert_eq!(target.request()["object"]["versionId"], "immutable");
        if let Some(proof) = self.proof.borrow().as_ref() {
            self.record("observed-absence")?;
            return Ok(proof.clone());
        }
        self.record("storage")?;
        if self.failure.get() == "forged" {
            return Ok(json!({"state":"absent"}));
        }
        assert!(self.physical.replace(false));
        let proof = absence(target);
        *self.proof.borrow_mut() = Some(proof.clone());
        self.record("removed")?;
        Ok(proof)
    }
}

impl CleanupStore for Local {
    async fn files(&self, _: Scope<'_>) -> Result<Vec<Value>> {
        Ok(vec![self.file.borrow().clone()])
    }
    async fn checkpoint(
        &self,
        _: Scope<'_>,
        prior: &Value,
        next: &Value,
        audit: &Value,
    ) -> Result<()> {
        self.record("checkpoint")?;
        if *self.file.borrow() != *prior {
            return Err(Error::Conflict);
        }
        *self.file.borrow_mut() = next.clone();
        self.audit.borrow_mut().push(audit.clone());
        Ok(())
    }
}
impl RepairStore for Local {
    async fn records(&self, _: Scope<'_>) -> Result<Vec<Value>> {
        let mut rows = vec![self.row.borrow().clone()];
        rows.extend(self.cursor.borrow().clone());
        Ok(rows)
    }
    async fn advance(&self, s: Scope<'_>, before: Option<&Value>, last: &Repair) -> Result<()> {
        self.record("advance")?;
        assert_eq!(self.cursor.borrow().as_ref(), before);
        *self.cursor.borrow_mut() = Some(
            json!({"id":s.cursor_id()?,"scopeId":s.creator,"instanceId":s.instance,"homeCellId":s.cell,
       "dataHomeRegion":s.region,"namespace":"runtime-source-file-upload-repair","value":{"schemaVersion":1,"after":last.journal_id}}),
        );
        Ok(())
    }
}

#[tokio::test]
async fn replay_every_durable_boundary_preserves_both_usage_facts_and_one_effect() {
    for fault in [
        "settle",
        "settled",
        "before-write",
        "intent",
        "storage",
        "removed",
        "proof",
        "negative",
        "debited",
        "accounted",
    ] {
        let host = Local::new("retained");
        host.failure.set(fault);
        assert_eq!(
            purge_cancelled(&host, scope(), "file", &|| 100).await,
            Err(Error::Uncertain),
            "{fault}"
        );
        if matches!(
            fault,
            "settle" | "settled" | "before-write" | "intent" | "storage"
        ) {
            assert!(host.physical.get());
        }
        if fault == "removed" {
            assert!(host.negatives.borrow().is_empty());
            assert!(host.row.borrow()["value"]["removal"].get("proof").is_none());
        }
        for now in [101, 102] {
            assert_eq!(
                purge_cancelled(&host, scope(), "file", &|| now).await,
                Ok(5),
                "{fault}"
            );
        }
        assert!(!host.physical.get());
        assert_eq!(
            host.calls
                .borrow()
                .iter()
                .filter(|&&s| s == "removed")
                .count(),
            1
        );
        assert_eq!(host.positives.borrow().len(), 1);
        assert_eq!(host.negatives.borrow().len(), 1);
        assert_eq!(
            host.row.borrow()["value"]["removal"]["proof"]["state"],
            "absent"
        );
        assert!(host.row.borrow()["value"]["removal"]["accountedAt"].is_string());
        assert_eq!(repair_turn(&host, scope(), 1, || 200).await, Ok(0));
    }
}

#[tokio::test]
async fn stale_cancellation_and_unverified_absence_never_reduce_usage() {
    for fault in ["changed", "forged"] {
        let host = Local::new("retained");
        host.failure.set(fault);
        assert!(
            purge_cancelled(&host, scope(), "file", &|| 100)
                .await
                .is_err()
        );
        assert!(host.physical.get());
        assert!(host.negatives.borrow().is_empty());
        if fault == "changed" {
            assert!(!host.calls.borrow().contains(&"storage"));
        }
    }
    let host = Local::new("completed");
    host.file.borrow_mut()["uploadState"] = json!("ready");
    assert_eq!(
        purge_cancelled(&host, scope(), "file", &|| 100).await,
        Err(Error::Conflict)
    );
    assert!(host.calls.borrow().is_empty());
}

#[tokio::test]
async fn sealed_or_never_issued_uploads_never_report_removed_bytes() {
    for phase in ["prepared", "issued", "closing"] {
        let host = Local::new(phase);
        for _ in 0..2 {
            assert_eq!(
                purge_cancelled(&host, scope(), "file", &|| 100).await,
                Ok(0)
            );
        }
        assert_eq!(host.row.borrow()["value"]["phase"], "sealed");
        assert_eq!(host.positives.borrow()[0]["reservedBytes"], 5);
        assert!(host.negatives.borrow().is_empty());
        assert!(!host.calls.borrow().contains(&"storage"));
        assert_eq!(host.calls.borrow().contains(&"seal"), phase != "prepared");
    }
}

#[tokio::test]
async fn late_upload_found_while_closing_must_be_charged_before_removal() {
    let host = Local::new("issued");
    host.physical.set(true);
    host.failure.set("receipt");
    assert!(
        purge_cancelled(&host, scope(), "file", &|| 100)
            .await
            .is_err()
    );
    assert!(host.physical.get());
    assert_eq!(host.row.borrow()["value"]["phase"], "retained");
    assert_eq!(
        purge_cancelled(&host, scope(), "file", &|| 101).await,
        Ok(5)
    );
    assert_eq!(host.positives.borrow()[0]["storageBytesDelta"], 5);
    assert_eq!(host.negatives.borrow()[0]["storageBytesRemoved"], 5);
}

#[tokio::test]
async fn cleanup_retries_redact_storage_failures_and_checkpoint_both_outcomes() {
    let host = Local::new("retained");
    host.failure.set("removed");
    let first = run_cleanup(&host, scope(), 1, || 100).await.unwrap();
    assert_eq!(first[0].next_attempt_at, iso(60_100).unwrap());
    assert_eq!(
        host.file.borrow()["cancellation"]["cleanupError"],
        RETRY_MESSAGE
    );
    assert_eq!(
        host.audit.borrow()[0]["action"],
        "source_file.upload.cleanup_failed"
    );
    assert!(
        run_cleanup(&host, scope(), 1, || 60_099)
            .await
            .unwrap()
            .is_empty()
    );
    let second = run_cleanup(&host, scope(), 1, || 60_100).await.unwrap();
    assert_eq!(second[0].next_attempt_at, iso(180_100).unwrap());
    assert!(
        host.file.borrow()["cancellation"]
            .get("cleanupError")
            .is_none()
    );
    assert_eq!(
        host.audit.borrow()[1]["action"],
        "source_file.upload.cleanup_attempted"
    );
    assert_ne!(
        host.audit.borrow()[0]["auditId"],
        host.audit.borrow()[1]["auditId"]
    );
    assert_eq!(host.file.borrow()["revision"], 4);
    assert_eq!(host.negatives.borrow().len(), 1);
}

#[tokio::test]
async fn checkpoint_conflict_is_retryable_without_repeating_storage_or_accounting() {
    let host = Local::new("retained");
    host.failure.set("checkpoint");
    assert!(run_cleanup(&host, scope(), 1, || 100).await.is_err());
    assert!(host.audit.borrow().is_empty());
    assert_eq!(
        run_cleanup(&host, scope(), 1, || 101).await.unwrap().len(),
        1
    );
    assert_eq!(host.audit.borrow().len(), 1);
    assert_eq!(
        host.calls
            .borrow()
            .iter()
            .filter(|&&s| s == "storage")
            .count(),
        1
    );
    assert_eq!(host.negatives.borrow().len(), 1);
}

#[tokio::test]
async fn repair_advances_after_failure_and_recovers_the_same_journal() {
    let host = Local::new("issued");
    host.physical.set(true);
    host.failure.set("observe");
    assert_eq!(
        repair_turn(&host, scope(), 1, || 100).await,
        Err(Error::Uncertain)
    );
    assert!(host.cursor.borrow().is_some());
    assert_eq!(repair_turn(&host, scope(), 1, || 101).await, Ok(1));
    assert_eq!(host.positives.borrow().len(), 1);
    assert_eq!(host.row.borrow()["value"]["phase"], "retained");
    let fresh = Local::new("prepared");
    assert_eq!(repair_turn(&fresh, scope(), 1, || 4999).await, Ok(0));
    assert!(fresh.cursor.borrow().is_none());
    assert_eq!(repair_turn(&fresh, scope(), 1, || 5000).await, Ok(1));
    assert_eq!(fresh.row.borrow()["value"]["phase"], "sealed");
}

#[test]
fn binding_is_exact_even_with_shared_file_ids() {
    let row = journal("file", "retained");
    for wrong in [
        Scope {
            creator: "someone",
            ..scope()
        },
        Scope {
            tenant: "another",
            ..scope()
        },
        Scope {
            cell: "other",
            ..scope()
        },
        Scope {
            instance: "other",
            ..scope()
        },
        Scope {
            region: "other",
            ..scope()
        },
        Scope {
            bucket: "public",
            ..scope()
        },
    ] {
        assert!(Session::read(wrong, &row).is_err());
    }
    for key in ["", "../escape", "a/b", ".", "..", "a%2Fb", "a\\b"] {
        assert!(scope().object_key(key).is_err())
    }
    let mut other = row.clone();
    other["value"]["completedObject"]["versionId"] = json!("null");
    assert!(Session::read(scope(), &other).is_err());
    let mut duplicate = row.clone();
    duplicate["value"]["actorId"] = json!("new-owner");
    assert!(Session::read(scope(), &duplicate).is_err());
    let host = Session::read(scope(), &row).unwrap();
    assert!(host.committed_removal(&source("file")).is_err());
}

#[test]
fn current_s3_fence_must_be_an_independent_empty_version() {
    let row = journal("file", "retained");
    let target = Removal::from_session(&Session::read(scope(), &row).unwrap()).unwrap();
    let mut proof = absence(&target);
    let mut empty = target.request()["object"].clone();
    empty["versionId"] = json!("empty-fence");
    empty["byteLength"] = json!(0);
    empty["checksum"] = json!(digest(&[]));
    empty["contentType"] = json!("application/octet-stream");
    proof["fence"] = json!({"kind":"s3-current-version","object":empty});
    assert!(target.absence(&proof).is_ok());
    for (k, v) in [
        ("versionId", json!("immutable")),
        ("versionId", json!("null")),
        ("key", json!("other")),
        ("scope", json!("public")),
        ("byteLength", json!(5)),
        ("checksum", json!(digest(b"wrong"))),
        ("writtenAt", json!(iso(101).unwrap())),
    ] {
        let mut forged = proof.clone();
        forged["fence"]["object"][k] = v;
        assert!(target.absence(&forged).is_err(), "{k}");
    }
}

#[test]
fn contradictory_phase_evidence_requires_reconciliation() {
    let retained = journal("file", "retained");
    for (phase, key, value) in [
        (
            "prepared",
            "provider",
            retained["value"]["provider"].clone(),
        ),
        (
            "issued",
            "completedObject",
            retained["value"]["completedObject"].clone(),
        ),
        ("closing", "usageIntentId", json!("positive")),
        ("issued", "seal", json!({"state":"sealed"})),
        ("retained", "closureIntentId", json!("closure")),
        ("completed", "seal", json!({"state":"sealed"})),
        ("issued", "closingAt", json!(iso(500).unwrap())),
    ] {
        let mut row = journal("file", phase);
        row["value"][key] = value;
        assert!(Session::read(scope(), &row).is_err(), "{phase} {key}");
    }
}

#[tokio::test]
async fn delivery_can_remain_pending_for_repair_but_never_authorizes_removal() {
    let host = Local::new("retained");
    host.failure.set("pending");
    assert_eq!(
        recover(&host, scope(), "file", &|| 100).await,
        Ok(Recovery {
            phase: Phase::Retained,
            usage_pending: true
        })
    );
    assert_eq!(repair_turn(&host, scope(), 1, || 101).await, Ok(1));
    assert_eq!(
        purge_cancelled(&host, scope(), "file", &|| 102).await,
        Err(Error::AccountingPending)
    );
    assert!(host.physical.get());
    assert!(host.row.borrow()["value"].get("removal").is_none());
    host.failure.set("");
    assert_eq!(
        purge_cancelled(&host, scope(), "file", &|| 103).await,
        Ok(5)
    );
    assert_eq!(host.positives.borrow().len(), 1);
    assert_eq!(host.negatives.borrow().len(), 1);
}

#[tokio::test]
async fn a_changed_checkpoint_cannot_debit_the_original_ledger() {
    let host = Local::new("completed");
    host.failure.set("torn");
    assert_eq!(
        purge_cancelled(&host, scope(), "file", &|| 123).await,
        Err(Error::Conflict)
    );
    assert!(!host.physical.get());
    assert_eq!(host.positives.borrow().len(), 1);
    assert!(host.negatives.borrow().is_empty());
    assert!(
        host.row.borrow()["value"]["removal"]
            .get("accountedAt")
            .is_none()
    );
}

#[test]
fn a_storage_grant_cannot_cross_tenants_with_the_same_object_key() {
    let row = journal("file", "completed");
    let session = Session::read(scope(), &row).unwrap();
    let target = Removal::from_session(&session).unwrap();
    target.verify_scope(scope()).unwrap();
    for other in [
        Scope {
            tenant: "other",
            ..scope()
        },
        Scope {
            instance: "other",
            ..scope()
        },
        Scope {
            creator: "other",
            ..scope()
        },
        Scope {
            region: "other",
            ..scope()
        },
        Scope {
            cell: "other",
            ..scope()
        },
        Scope {
            bucket: "other",
            ..scope()
        },
    ] {
        assert_eq!(target.verify_scope(other), Err(Error::Scope));
    }
}

#[test]
fn settlement_cannot_be_acknowledged_under_another_home_or_fact() {
    for is_close in [false, true] {
        let mut row = journal("file", "closing");
        row["dataHomeAssignedAt"] = json!(iso(0).unwrap());
        row["routingRevision"] = json!(2);
        let session = Session::read(scope(), &row).unwrap();
        let seal = json!({"proofId":"physical-seal","closedAt":iso(16).unwrap(),"state":"sealed"});
        let object = receipt(&session.value()["object"]);
        let write = if is_close {
            session.close_with(&seal)
        } else {
            session.retain(&object)
        }
        .unwrap();
        let intent = write.intent();
        let mut actual = intent.pending().clone();
        assert!(intent.acknowledged(&actual).is_err());
        actual["revision"] = json!(1);
        assert_eq!(intent.acknowledged(&actual), Ok(false));
        actual["value"] = intent.acknowledged_value(&actual).unwrap();
        assert_eq!(intent.acknowledged(&actual), Ok(true));
        for bad in [
            "homeCellId",
            "instanceId",
            "scopeId",
            "id",
            "key",
            "dataHomeRegion",
            "dataHomeAssignedAt",
            "routingRevision",
            "namespace",
        ] {
            let mut other = actual.clone();
            other[bad] = json!("different");
            assert_eq!(intent.acknowledged(&other), Err(Error::Conflict));
        }
        for field in ["input", "fingerprint", "state"] {
            let mut other = actual.clone();
            other["value"][field] = json!("other");
            assert_eq!(intent.acknowledged(&other), Err(Error::Conflict));
        }
        let mut next = row.clone();
        next["value"] = write.journal().clone();
        let committed = Session::read(scope(), &next).unwrap();
        assert_eq!(
            committed.durable_intent().unwrap().pending(),
            intent.pending()
        );
        assert_eq!(committed.retain(&object).is_ok(), !is_close);
        assert_eq!(committed.close_with(&seal).is_ok(), is_close);
        next["value"][if is_close {
            "closureIntentId"
        } else {
            "usageIntentId"
        }] = json!("foreign");
        assert!(
            Session::read(scope(), &next)
                .unwrap()
                .durable_intent()
                .is_err()
        );
    }
}

mod finalization_contract {
    use super::*;
    use crate::finalization::*;
    struct Fixture {
        revoked: Cell<bool>,
        fault: &'static str,
        checks: Cell<u32>,
        calls: Cell<u32>,
        writes: Cell<u32>,
    }
    fn observed(file: Value, guard: u32) -> Observation<u32> {
        let creator = json!({"id":"creator","instanceId":"instance","homeCellId":"cell","dataHomeRegion":"region",
            "dataHomeAssignedAt":iso(0).unwrap(),"routingRevision":1,"subjectId":"creator-user"});
        let access = json!({"actorUserId":"creator-user","isAdmin":false,"expectedOwner":creator,"expectedRole":null,"expectedMember":null});
        Observation {
            creator,
            file,
            access,
            guard,
            grant: Grant::Reserved,
        }
    }
    impl Host for Fixture {
        type Guard = u32;
        async fn observe(&self, s: &Session<'_>) -> Result<Option<Observation<u32>>> {
            let n = self.checks.get() + 1;
            self.checks.set(n);
            if self.revoked.get() {
                return Ok(None);
            }
            let mut file = source("file");
            if !(n == 2 && self.fault == "cancel") {
                file.as_object_mut().unwrap().remove("cancellation");
                file["uploadState"] = json!("pending");
            }
            file["metadata"] = json!({"prior":"kept"});
            let mut o = observed(file, n);
            match self.fault {
                "bad-admin" => {
                    o.access = json!({"actorUserId":"creator-user","isAdmin":true,
                    "expectedRole":{"userId":"creator-user","role":"reader","revision":1,
                        "updatedAt":iso(0).unwrap(),"updatedByUserId":"test"}})
                }
                "inactive" => {
                    o.access = json!({"actorUserId":"creator-user","isAdmin":false,
                    "expectedMember":{"role":"editor","active":false,"userId":"creator-user","creatorId":"creator"}})
                }
                "wrong-tenant" => o.file["tenantId"] = json!("other"),
                "unrelated" => o.file["storageKey"] = json!("other"),
                _ => {}
            }
            if n == 2 {
                let mut settled = s.durable_intent()?.pending().clone();
                settled["value"]["state"] = json!("settled");
                settled["revision"] = json!(2);
                match self.fault {
                    "foreign" => o.creator["homeCellId"] = json!("away"),
                    "actor" => o.access["actorUserId"] = json!("another"),
                    "edit" => o.file["revision"] = json!(3),
                    "pending" => settled["value"]["state"] = json!("pending"),
                    "tamper" => settled["value"]["input"]["storageBytesDelta"] = json!(6),
                    _ => {}
                }
                o.grant = Grant::SettledUnderCurrentPolicy(settled);
            }
            Ok(Some(o))
        }
        async fn prepare(&self, s: &Session<'_>, _: &Value) -> Result<Value> {
            assert_eq!(self.checks.get(), 1);
            self.calls.set(self.calls.get() + 1);
            if self.fault == "revoke" {
                self.revoked.set(true);
            }
            let mut p = json!({"sizeBytes":5,"checksumSha256":s.value()["object"]["checksum"],"metadata":{"prior":"kept","verified":true}});
            match self.fault {
                "loss" => p["metadata"] = json!({}),
                "nested" => p["metadata"]["bad"] = json!([]),
                "unknown" => p["url"] = json!("unexpected"),
                "wrong" => p["checksumSha256"] = json!(digest(b"other")),
                _ => {}
            }
            Ok(p)
        }
        async fn accept(&self, _: &Session<'_>, guard: u32, change: &Ready) -> Result<()> {
            assert_eq!(guard, 2);
            assert_eq!(change.file()["metadata"]["prior"], "kept");
            assert_eq!(change.file()["revision"], 3);
            assert_eq!(change.audit()["actorRole"], "creator");
            assert_eq!(change.journal()["phase"], "completed");
            self.writes.set(self.writes.get() + 1);
            if self.fault == "lost" {
                Err(Error::Uncertain)
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn untrusted_or_already_finished_inputs_never_start_byte_io() {
        for fault in [
            "bad-admin",
            "inactive",
            "wrong-tenant",
            "unrelated",
            "completed",
            "issued",
            "revoked",
        ] {
            let phase = match fault {
                "completed" | "issued" => fault,
                _ => "retained",
            };
            let mut row = journal("file", "issued");
            row["dataHomeAssignedAt"] = json!(iso(0).unwrap());
            row["routingRevision"] = json!(1);
            if phase != "issued" {
                let write = Session::read(scope(), &row)
                    .unwrap()
                    .retain(&receipt(&row["value"]["object"]))
                    .unwrap();
                row["value"] = write.journal().clone();
                row["value"]["phase"] = json!(phase);
            }
            let host = Fixture {
                fault,
                revoked: Cell::new(fault == "revoked"),
                checks: Cell::new(0),
                calls: Cell::new(0),
                writes: Cell::new(0),
            };
            let s = Session::read(scope(), &row).unwrap();
            let result = finalize(&host, &s, || 120).await;
            match fault {
                "completed" => assert_eq!(result, Ok(Outcome::Completed)),
                "inactive" | "revoked" => assert_eq!(result, Ok(Outcome::Retained)),
                "unrelated" | "issued" => assert_eq!(result, Err(Error::Conflict), "{fault}"),
                _ => assert_eq!(result, Err(Error::Scope), "{fault}"),
            }
            assert_eq!(host.checks.get(), u32::from(phase == "retained"));
            assert_eq!(host.calls.get(), 0);
            assert_eq!(host.writes.get(), 0);
        }
    }

    #[tokio::test]
    async fn acceptance_rechecks_access_and_facts_after_preparation() {
        let mut row = journal("file", "issued");
        row["dataHomeAssignedAt"] = json!(iso(0).unwrap());
        row["routingRevision"] = json!(1);
        let physical = Session::read(scope(), &row)
            .unwrap()
            .retain(&receipt(&row["value"]["object"]))
            .unwrap();
        row["value"] = physical.journal().clone();
        let s = Session::read(scope(), &row).unwrap();
        for fault in [
            "normal", "revoke", "actor", "cancel", "edit", "foreign", "pending", "tamper", "loss",
            "nested", "wrong", "unknown", "lost",
        ] {
            let host = Fixture {
                fault,
                revoked: Cell::new(false),
                checks: Cell::new(0),
                calls: Cell::new(0),
                writes: Cell::new(0),
            };
            let result = finalize(&host, &s, || 120).await;
            match fault {
                "normal" => assert_eq!(result, Ok(Outcome::Activated)),
                "revoke" | "cancel" => assert_eq!(result, Ok(Outcome::Retained)),
                "lost" => assert_eq!(result, Err(Error::Uncertain)),
                _ => assert!(result.is_err(), "{fault}"),
            }
            assert_eq!(
                host.writes.get(),
                u32::from(matches!(fault, "normal" | "lost"))
            );
            assert_eq!(host.calls.get(), 1);
            assert_eq!(s.phase(), Phase::Retained);
        }
    }
}
