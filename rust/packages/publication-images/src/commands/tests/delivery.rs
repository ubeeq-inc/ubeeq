use super::*;

fn prepared() -> (Value, Value) {
    let (work, mut p) = rows();
    p["preparationVersion"] = json!(1);
    p["account"] = account();
    p["connectionId"] = json!("connected");
    (work, p)
}
fn image() -> Value {
    let hash = "a".repeat(64);
    json!({"schemaVersion":1,"publicationId":"publication","workId":"work","workRevision":6,
        "configurationRevision":0,"connectionId":"connected","account":account(),
        "metadata":{"label":"text"},"metadataFingerprint":hash,"dependencyFingerprint":hash,
        "imageFingerprint":hash,"source":{"assetId":"image","checksum":hash},
        "file":{"fileReference":"private-ref","checksum":hash,"sizeBytes":1000,"mimeType":"image/png","width":50,"height":30},
        "variant":"share","imageChoice":"saved","recipeFingerprint":hash,
        "targets":[{"id":"second","access":"private"},{"id":"first","access":"private"}],"desiredStatus":"draft"})
}
impl DeliveryTransaction for Db {
    fn authorize_delivery(&self, _: &Subject<'_>, action: DeliveryAction) -> Result<(), Failure> {
        if self.revoked || (self.hold && action == DeliveryAction::Approve) {
            return Err(NOT_FOUND);
        }
        Ok(())
    }
    async fn review_snapshot(&self, _: &Subject<'_>) -> Result<Value, Failure> {
        if self.stale {
            panic!("a replay must not rebuild the reviewed file");
        }
        Ok(self.image.clone().unwrap_or_else(image))
    }
}
fn approve(s: &Subject<'_>, tx: &Db) -> Result<DeliveryPlan, Failure> {
    run(s.approve_image(tx, "stable", "CREATE", &fingerprint(&image()).unwrap()))
}
fn created(s: &Subject<'_>) -> Db {
    let result = approve(s, &Db::default()).unwrap();
    Db {
        claims: result.change.claims,
        operation: Some(result.operation),
        stale: true,
        ..Db::default()
    }
}
#[test]
fn one_transaction_has_a_guarded_update_and_a_private_snapshot() {
    let (w, p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let tx = Db::default();
    let review = run(s.review_image(&tx)).unwrap();
    assert_eq!(review.snapshot, image());
    let plan = approve(&s, &tx).unwrap();
    let id = &plan.operation["id"];
    assert_eq!(plan.change.work_revision, 6);
    assert_eq!(plan.change.publication_revision, 5);
    assert_eq!(plan.change.claims.len(), 1);
    assert!(!plan.change.replayed);
    let next = plan.change.update.unwrap();
    assert_eq!(next["revision"], 6);
    assert_eq!(next["notes"], p["notes"]);
    assert_eq!(&next["activeOperationId"], id);
    assert_eq!(plan.operation["operation"]["snapshot"], review.snapshot);
    assert_eq!(
        plan.operation["operation"]["reviewFingerprint"],
        review.fingerprint
    );
    assert_eq!(plan.operation["operation"]["state"], "PREPARED");
    assert_eq!(plan.operation["operation"]["fencingGeneration"], 0);
    let outbox = plan.outbox.unwrap();
    assert_eq!(&outbox["operationId"], id);
    assert_eq!(outbox["state"], "pending");
    let audit = plan.change.audit.unwrap();
    assert_eq!(audit["action"], "publication.approved");
    assert_eq!(&audit["payload"]["operationId"], id);
    for row in [audit, outbox, plan.change.claims[0].clone()] {
        assert!(!row.to_string().contains("private-ref"));
        assert_eq!(row["homeCellId"], "home");
    }
}
#[test]
fn replay_rechecks_authority_without_scheduling_or_reopening_the_file() {
    let (w, p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = created(&s);
    tx.operation.as_mut().unwrap()["operation"]["state"] = json!("AMBIGUOUS");
    let result = approve(&s, &tx).unwrap();
    assert_eq!(result.operation["operation"]["state"], "AMBIGUOUS");
    assert!(
        result.change.replayed
            && result.change.update.is_none()
            && result.change.audit.is_none()
            && result.change.claims.is_empty()
            && result.outbox.is_none()
    );
    let err = run(s.approve_image(&tx, "stable", "CREATE", &"b".repeat(64)))
        .err()
        .unwrap();
    assert_eq!(err.code, CONFLICT);
    tx.revoked = true;
    assert_eq!(approve(&s, &tx).err().unwrap(), NOT_FOUND);
}
#[test]
fn an_incomplete_or_foreign_receipt_cannot_be_used_even_if_the_request_hash_matches() {
    let (w, p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    for path in [
        "/creatorId",
        "/instanceId",
        "/homeCellId",
        "/dataHomeRegion",
        "/workId",
        "/publicationId",
        "/kind",
        "/operationId",
    ] {
        let mut tx = created(&s);
        *tx.claims[0].pointer_mut(path).unwrap() = json!("other");
        assert_eq!(approve(&s, &tx).err().unwrap().code, RECONCILE, "{path}");
    }
    for path in [
        "/id",
        "/creatorId",
        "/instanceId",
        "/homeCellId",
        "/dataHomeRegion",
        "/workId",
        "/operation/operationId",
        "/operation/publicationId",
        "/operation/kind",
        "/operation/reviewFingerprint",
        "/operation/snapshot/file/fileReference",
    ] {
        let mut tx = created(&s);
        *tx.operation.as_mut().unwrap().pointer_mut(path).unwrap() = json!("other");
        assert_eq!(approve(&s, &tx).err().unwrap().code, RECONCILE, "{path}");
    }
    let mut tx = created(&s);
    tx.operation = None;
    assert_eq!(approve(&s, &tx).err().unwrap().code, RECONCILE);
}
#[test]
fn only_a_terminal_operation_bound_to_the_same_subject_allows_a_new_request() {
    let (w, mut p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = created(&s);
    tx.stale = false;
    tx.claims.clear();
    let op = tx.operation.as_mut().unwrap();
    op["id"] = json!("earlier");
    op["operation"]["operationId"] = json!("earlier");
    p["activeOperationId"] = json!("earlier");
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    for state in [
        "PREPARED",
        "IN_FLIGHT",
        "AMBIGUOUS",
        "CONFIRMED",
        "CANCELLED",
        "FAILED",
    ] {
        tx.operation.as_mut().unwrap()["operation"]["state"] = json!(state);
        assert_eq!(
            approve(&s, &tx).is_ok(),
            matches!(state, "CONFIRMED" | "CANCELLED" | "FAILED")
        );
    }
    tx.operation.as_mut().unwrap()["homeCellId"] = json!("other");
    assert_eq!(approve(&s, &tx).err().unwrap().code, "publication_busy");
}
#[test]
fn approved_media_targets_order_and_audience_cannot_change_before_commit() {
    let (w, p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut reversed = image();
    reversed["targets"].as_array_mut().unwrap().reverse();
    for updated in [
        reversed,
        {
            let mut row = image();
            row["desiredStatus"] = json!("live");
            row
        },
        {
            let mut row = image();
            row["file"]["fileReference"] = json!("another");
            row
        },
    ] {
        let tx = Db {
            image: Some(updated),
            ..Db::default()
        };
        assert_eq!(
            approve(&s, &tx).err().unwrap().code,
            "publication_review_stale"
        );
    }
}
#[test]
fn review_permission_is_distinct_from_approval() {
    let (w, p) = prepared();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = Db {
        hold: true,
        ..Db::default()
    };
    assert!(run(s.review_image(&tx)).is_ok());
    assert_eq!(approve(&s, &tx).err().unwrap(), NOT_FOUND);
    tx.revoked = true;
    assert_eq!(run(s.review_image(&tx)).err().unwrap(), NOT_FOUND);
}
#[test]
fn exact_remote_identity_includes_the_ownership_boundary() {
    let (w, mut p) = prepared();
    p["remoteId"] = json!("remote");
    p["remoteBinding"] = json!({"providerNamespace":"gallery.example","remoteId":"remote","objectType":"image","ownershipBoundary":"principal"});
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut v = image();
    v["remoteBinding"] = p["remoteBinding"].clone();
    let mut tx = Db {
        image: Some(v.clone()),
        ..Db::default()
    };
    let hash = run(s.review_image(&tx)).unwrap().fingerprint;
    assert!(run(s.approve_image(&tx, "existing", "UPDATE", &hash)).is_ok());
    assert_eq!(approve(&s, &tx).err().unwrap().code, IDENTITY);
    v["remoteBinding"]["ownershipBoundary"] = json!("other");
    tx.image = Some(v);
    assert_eq!(
        run(s.review_image(&tx)).err().unwrap().code,
        "publication_review_stale"
    );
}
