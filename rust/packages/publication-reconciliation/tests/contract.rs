use serde_json::{Value, json};
use ubeeq_publication_reconciliation::{
    Action, ConfirmationRequired, Resolution, Snapshot, Status, compare,
    ghost::EditablePublication, observe, resolve, stable_json,
};

fn fields(data: Value) -> Snapshot {
    serde_json::from_value(data).unwrap()
}

#[test]
fn missing_null_and_converged_changes_remain_distinct() {
    let before = fields(json!({"title": "old","tag":null}));
    let local = fields(json!({"title":"new","slug":null}));
    let remote = fields(json!({"title":"new","tag":null}));
    let report = compare(&before, &local, &remote);
    assert_eq!(report.status, Status::NonConflictingChanges);
    assert_eq!(
        json!(report.fields),
        json!([
            {"field":"slug","local":null,"localChanged":true,"remoteChanged":false,"conflict":false},
            {"field":"tag","lastSynced":null,"remote":null,"localChanged":true,"remoteChanged":false,"conflict":false},
            {"field":"title","lastSynced":"old","local":"new","remote":"new","localChanged":true,"remoteChanged":true,"conflict":false},
        ])
    );
}

#[test]
fn nested_permutations_keep_duplicates_and_original_report_order() {
    let a = fields(json!({"data":[{"z":[2,1,1],"a":0},"y","x"]}));
    let b = fields(json!({"data":["x","y",{"a":0,"z":[1,2,1]}]}));
    let c = fields(json!({"data":[{"a":0,"z":[2,1]},"y","x"]}));
    assert_eq!(stable_json(&a), stable_json(&b));
    assert_eq!(compare(&a, &b, &a).status, Status::InSync);
    assert_eq!(compare(&a, &b, &c).status, Status::RemoteNewer);
    let local = compare(&a, &c, &b);
    assert_eq!(local.status, Status::LocalNewer);
    assert_eq!(local.fields[0].local.as_ref().unwrap(), &c["data"]);
}

#[test]
fn observations_keep_last_sync_through_conflicts() {
    let mut base = fields(json!({"id":1}));
    let local = fields(json!({"id":2}));
    let mut remote = fields(json!({"id":3}));
    let result = observe(Some(&base), &local, &remote, "t1");
    assert_eq!(result.report.status, Status::Conflict);
    assert_eq!(
        observe(None, &local, &remote, "t1").report.status,
        Status::LocalNewer
    );
    remote.clear();
    base.clear();
    assert_eq!(result.baseline["id"], 1);
    assert_eq!(result.remote["id"], 3);
    assert_eq!(result.report.fields[0].last_synced, Some(json!(1)));
}

#[test]
fn confirmed_resolution_never_mutates_either_input() {
    let a = fields(json!({"local":true}));
    let b = fields(json!({"remote":true,"binding":"old"}));
    for action in [
        Action::AcceptRemote,
        Action::KeepLocal,
        Action::CreateDetachedCopy,
    ] {
        assert_eq!(
            resolve(
                &a,
                &b,
                Resolution {
                    action,
                    confirmed: false
                },
                &[]
            ),
            Err(ConfirmationRequired)
        );
        let resolved = resolve(
            &a,
            &b,
            Resolution {
                action,
                confirmed: true,
            },
            &["binding"],
        )
        .unwrap();
        assert_eq!(
            &resolved.local,
            if action == Action::AcceptRemote {
                &b
            } else {
                &a
            }
        );
        if action == Action::CreateDetachedCopy {
            assert_eq!(resolved.detached_copy, Some(fields(json!({"remote":true}))));
        } else {
            assert!(resolved.detached_copy.is_none());
        }
    }
    assert_eq!(b["binding"], "old");
}

#[test]
fn ghost_uses_ordered_hash_and_excludes_non_editable_fields() {
    let mut input: EditablePublication = serde_json::from_value(json!({
        "title":"Test", "lexical":"{}", "visibility":"paid", "tags":["red","blue"],
        "canonicalUrlPolicy":"", "status":"scheduled", "idempotencyKey":"sentinel",
    }))
    .unwrap();
    let first = input.snapshot();
    assert_eq!(first.len(), 10);
    assert_eq!(first["canonicalUrlPolicy"], "ghost");
    assert!(!first.contains_key("idempotencyKey"));
    let hash = input.publication_hash();
    input.tags.reverse();
    assert_ne!(hash, input.publication_hash());
    assert_eq!(
        compare(&first, &input.snapshot(), &first).status,
        Status::InSync
    );
    assert!(
        serde_json::from_value::<EditablePublication>(
            json!({"title":"Test","tags":[],"lexical":"{}","visibility":"unknown"})
        )
        .is_err()
    );
}
