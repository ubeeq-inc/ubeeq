use super::*;
mod delivery;
use std::task::{Context, Poll, Waker};

fn run<T>(f: impl Future<Output = T>) -> T {
    match std::pin::pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("fixture reads must be immediate"),
    }
}

const SCOPE: Scope = Scope {
    instance: "instance",
    creator: "creator",
    work: "work",
    publication: "publication",
    home_cell: "home",
};
fn rows() -> (Value, Value) {
    let mut work = json!({"id":"work","instanceId":"instance","creatorId":"creator","homeCellId":"home","dataHomeRegion":"region",
         "dataHomeAssignedAt":"2026-10-10T00:00:00Z","routingRevision":1,"status":"draft","revision":6});
    let mut p = work.clone();
    p["id"] = json!("publication");
    p["workId"] = json!("work");
    p["revision"] = json!(5);
    p["destination"] = json!("gallery");
    p["notes"] = json!({"retained":true});
    work["status"] = json!("ready");
    (work, p)
}

#[derive(Default)]
struct Db {
    image: Option<Value>,
    claims: Vec<Value>,
    revoked: bool,
    hold: bool,
    stale: bool,
    operation: Option<Value>,
}
impl Transaction for Db {
    fn authorize(&self, _: &Subject<'_>, _: Action) -> Result<(), Failure> {
        if self.revoked { Err(NOT_FOUND) } else { Ok(()) }
    }
    fn watermark(&self, v: &Value) -> Result<Value, Error> {
        if !v.is_object() {
            return Err(Error::InvalidSelection);
        }
        Ok(v.clone())
    }
    fn validate_selection(&self, _: &Subject<'_>, _: &Value, _: &Value) -> Result<(), Failure> {
        if self.stale {
            Err(Failure::new(
                "publication_context_unavailable",
                "Unavailable.",
            ))
        } else {
            Ok(())
        }
    }
    async fn validate_legacy(&self, _: &Subject<'_>) -> Result<(), Failure> {
        if self.hold {
            Err(Failure::new(RECONCILE, "Reconcile."))
        } else {
            Ok(())
        }
    }
    async fn claim(&self, id: &str) -> Result<Option<Value>, Failure> {
        Ok(self.claims.iter().find(|r| r["id"] == id).cloned())
    }
    async fn operation(&self, _: &str) -> Result<Option<Value>, Failure> {
        Ok(self.operation.clone())
    }
}

#[test]
fn requires_the_same_instance_creator_work_publication_cell_and_routing_epoch() {
    let (w, p) = rows();
    for name in [
        "instanceId",
        "creatorId",
        "workId",
        "id",
        "homeCellId",
        "dataHomeRegion",
        "routingRevision",
    ] {
        let mut wrong = p.clone();
        wrong[name] = json!("another");
        assert_eq!(
            Subject::new(SCOPE, &w, &wrong).err(),
            Some(NOT_FOUND),
            "{name}"
        );
    }
    let mut w = w;
    w["status"] = json!("archived");
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    assert_eq!(
        run(s.configure(&Db::default(), "a", Some(&json!(0)), &inherited_selection()))
            .unwrap_err()
            .code,
        "publication_image_unavailable"
    );
}

#[test]
fn replay_preserves_receipt_checks_actor_and_does_not_overwrite_later_edits() {
    let (w, p) = rows();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = Db::default();
    let mut sel = inherited_selection();
    sel["variant"] = json!({"mode":"override","value":"share"});
    let first = run(s.configure(&tx, "abc", Some(&json!(0)), &sel)).unwrap();
    assert_eq!(
        (
            first.work_revision,
            first.publication_revision,
            first.applied_revision
        ),
        (6, 5, Some(1))
    );
    assert_eq!(
        first.audit.unwrap()["action"],
        "publication.image-configured"
    );
    let mut next = first.update.unwrap();
    assert_eq!(next["revision"], 6);
    assert_eq!(next["notes"], p["notes"]);
    next["imageSelection"] = inherited_selection();
    next["configurationRevision"] = json!(2);
    next["revision"] = json!(7);
    let s = Subject::new(SCOPE, &w, &next).unwrap();
    tx.claims = first.claims;
    let replay = run(s.configure(&tx, "abc", Some(&json!(0)), &sel)).unwrap();
    assert!(
        replay.replayed
            && replay.audit.is_none()
            && replay.claims.is_empty()
            && replay.update.is_none()
    );
    assert_eq!(replay.applied_revision, Some(1));
    assert_eq!(
        run(s.configure(&tx, "abc", Some(&json!(0)), &inherited_selection()))
            .unwrap_err()
            .code,
        CONFLICT
    );
    tx.revoked = true;
    assert_eq!(
        run(s.configure(&tx, "abc", Some(&json!(0)), &sel)),
        Err(NOT_FOUND)
    );
    tx.revoked = false;
    tx.claims[0]["creatorId"] = json!("other");
    assert_eq!(
        run(s.configure(&tx, "abc", Some(&json!(0)), &sel))
            .unwrap_err()
            .code,
        CONFLICT
    );
}

#[test]
fn unchanged_selection_guards_the_publication_and_claims_the_request() {
    let (w, mut p) = rows();
    let tx = Db::default();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let plan = run(s.configure(&tx, "n", Some(&json!(0)), &inherited_selection())).unwrap();
    assert!(plan.update.is_none() && !plan.replayed && plan.audit.is_some());
    assert_eq!(plan.claims[0]["configurationRevision"], 0);
    p["unresolvedImageContext"] = json!({"sourceCollectionId":"restored"});
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let next = run(s.configure(&tx, "fix", Some(&json!(0)), &inherited_selection()))
        .unwrap()
        .update
        .unwrap();
    assert_eq!(next["configurationRevision"], 1);
    assert!(next.get("unresolvedImageContext").is_none());
}

#[test]
fn rejects_invalid_stale_exhausted_or_unavailable_settings() {
    let (w, mut p) = rows();
    let tx = Db::default();
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let sel = inherited_selection();
    for input in [
        None,
        Some(json!(false)),
        Some(json!(-1)),
        Some(json!(null)),
        Some(json!(1.5)),
        Some(json!(MAX_REVISION + 1)),
    ] {
        assert_eq!(
            run(s.configure(&tx, "x", input.as_ref(), &sel))
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }
    assert_eq!(
        run(s.configure(&tx, " ", Some(&json!(0)), &sel)),
        Err(INVALID_ID)
    );
    assert_eq!(
        run(s.configure(&tx, "x", Some(&json!(1)), &sel))
            .unwrap_err()
            .code,
        REVISION
    );
    assert_eq!(
        run(s.configure(
            &Db {
                stale: true,
                ..Db::default()
            },
            "x",
            Some(&json!(0)),
            &sel
        ))
        .unwrap_err()
        .code,
        "publication_context_unavailable"
    );
    p["configurationRevision"] = json!(MAX_REVISION);
    p["unresolvedImageContext"] = json!({});
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    assert_eq!(
        run(s.configure(&tx, "x", Some(&json!(MAX_REVISION)), &sel))
            .unwrap_err()
            .message,
        "Configuration revision is exhausted."
    );
}

fn account() -> Value {
    json!({"providerNamespace":"gallery.example","remoteAccountId":"person"})
}
fn target(account: &Value) -> Target<'_> {
    Target {
        connection: "linked",
        account,
        expected_work_revision: 6,
        remote: None,
    }
}

#[test]
fn conflicting_prior_remote_binding_needs_reconciliation() {
    let (w, mut p) = rows();
    p["remoteId"] = json!("remote");
    let binding = json!({"providerNamespace":"gallery.example","objectType":"image",
        "ownershipBoundary":"global","remoteId":"remote"});
    p["remoteBinding"] = binding.clone();
    p["remoteBinding"]["objectType"] = json!("draft");
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let account = account();
    let mut t = target(&account);
    t.remote = Some(&binding);
    let plan = run(s.prepare(
        &Db::default(),
        Preparation::Adopt(t),
        "id",
        5,
        "key",
        &json!({}),
    ));
    assert_eq!(plan.unwrap_err().code, IDENTITY);
}

#[test]
fn adoption_preserves_remote_binding_and_rejects_claim_collisions() {
    let (w, mut p) = rows();
    p["remoteId"] = json!("remote");
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let account = account();
    let binding = json!({"providerNamespace":"gallery.example","objectType":"image","ownershipBoundary":"global","remoteId":"remote"});
    let mut tx = Db::default();
    let mut target = target(&account);
    let intent = json!({"feed":"gallery"});
    assert_eq!(
        run(s.prepare(&tx, Preparation::Adopt(target), "id", 5, "key", &intent))
            .unwrap_err()
            .code,
        IDENTITY
    );
    target.remote = Some(&binding);
    let command = Preparation::Adopt(target);
    let plan = run(s.prepare(&tx, command, "id", 5, "key", &intent)).unwrap();
    assert_eq!(plan.claims.len(), 4);
    let next = plan.update.unwrap();
    assert_eq!(next["remoteBinding"], binding);
    assert_eq!(next["imageSelection"], inherited_selection());
    tx.claims = plan.claims;
    let managed = Subject::new(SCOPE, &w, &next).unwrap();
    let repeat = run(managed.prepare(&tx, command, "id", 5, "key", &intent)).unwrap();
    assert!(repeat.replayed && repeat.claims.is_empty() && repeat.audit.is_none());
    tx.claims
        .iter_mut()
        .find(|c| c["kind"] == "remote")
        .unwrap()["publicationId"] = json!("another");
    assert_eq!(
        run(s.prepare(&tx, command, "second", 5, "key", &intent))
            .unwrap_err()
            .code,
        IDENTITY
    );
}

#[test]
fn adaptation_requires_original_unbound_draft_and_verified_receipt() {
    let (w, mut p) = rows();
    let account = account();
    p["copy"] = json!({"account":account,"slotId":"slot","creationRequestId":"request","purpose":"COLLECTION_FULL","context":{"collectionId":"album"}});
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = Db {
        hold: true,
        ..Db::default()
    };
    let kind = Preparation::Adapt(target(&account));
    let intent = json!({});
    assert_eq!(
        run(s.prepare(&tx, kind, "id", 5, "key", &intent))
            .unwrap_err()
            .code,
        RECONCILE
    );
    tx.hold = false;
    let plan = run(s.prepare(&tx, kind, "id", 5, "key", &intent)).unwrap();
    let mut next = plan.update.unwrap();
    assert_eq!(p["copy"], next["copy"]);
    assert_eq!(plan.claims.len(), 4);
    tx.claims = plan.claims;
    let managed = Subject::new(SCOPE, &w, &next).unwrap();
    run(managed.check_managed(&tx)).unwrap();
    assert_eq!(
        copy_claim_keys(&s).unwrap(),
        copy_claim_keys(&managed).unwrap()
    );
    next["copy"]["slotId"] = json!("changed");
    let changed = Subject::new(SCOPE, &w, &next).unwrap();
    assert_eq!(run(changed.check_managed(&tx)).unwrap_err().code, RECONCILE);
}

#[test]
fn moves_require_terminal_owned_operation_and_keep_prior_claims() {
    let (w, mut p) = rows();
    p["preparationVersion"] = json!(1);
    p["currentTargetKey"] = json!("old");
    p["connectionId"] = json!("linked");
    p["account"] = account();
    p["activeOperationId"] = json!("op");
    let s = Subject::new(SCOPE, &w, &p).unwrap();
    let mut tx = Db::default();
    let mut op = json!({"instanceId":"instance","creatorId":"creator","workId":"work","homeCellId":"home",
        "operation":{"operationId":"op","publicationId":"publication","state":"AMBIGUOUS"}});
    let run_move = |tx: &Db| run(s.prepare(tx, Preparation::Move, "id", 5, "new", &json!({})));
    assert_eq!(run_move(&tx).unwrap_err().code, "publication_busy");
    tx.operation = Some(op.clone());
    assert_eq!(run_move(&tx).unwrap_err().code, "publication_busy");
    op["operation"]["state"] = json!("CONFIRMED");
    tx.operation = Some(op);
    let plan = run_move(&tx).unwrap();
    assert_eq!(plan.claims.len(), 2);
    assert_eq!(plan.audit.unwrap()["payload"]["from"], "old");
    assert_eq!(plan.update.unwrap()["currentTargetKey"], "new");
    tx.operation.as_mut().unwrap()["instanceId"] = json!("other");
    assert_eq!(run_move(&tx).unwrap_err().code, "publication_busy");
}
