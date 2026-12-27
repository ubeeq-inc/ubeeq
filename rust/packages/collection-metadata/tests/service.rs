use serde_json::{Value, json};
use ubeeq_collection_metadata::{service::*, *};

#[derive(Default)]
struct Port {
    ids: usize,
    reads: usize,
    permissions_lost: bool,
    foreign: bool,
    damaged: bool,
    remote_edit: bool,
    offline: bool,
}
fn ep() -> Value {
    json!({"identity":"site:1","kind":"platform","platform":"site","title":"Articles","remoteCollectionId":"1"})
}
fn original() -> Value {
    json!({"tenantId":"tenant","creatorId":"creator","cellId":"cell","collectionId":"album",
"updatedAt":"2026-04-01T05:00:00.000Z","title":"Original","description":"Unchanged","revision":5,"status":"draft"})
}

impl Context for Port {
    fn now(&self) -> String {
        "2026-04-02T05:00:00.000Z".into()
    }
    fn create_id(&mut self) -> String {
        self.ids += 1;
        format!("id-{}", self.ids)
    }
}
impl Host for Port {
    fn tenant(&self) -> &str {
        "tenant"
    }
    fn creator(&self) -> &str {
        "creator"
    }
    fn cell(&self) -> &str {
        "cell"
    }
    fn enabled(&self) -> bool {
        true
    }
    fn can_manage(&self, actor: &str) -> bool {
        actor == "owner" && !self.permissions_lost
    }
    fn legacy(&self, _: &Value) -> Result<Legacy> {
        Ok(Legacy {
            endpoints: vec![ep(), ep()],
            publication_identities: vec!["native:tenant:album:site".into()],
        })
    }
    fn endpoints(&self, _: &Value, _: &str) -> Result<Vec<Value>> {
        Ok(vec![ep()])
    }
    fn validate_destination(&self, _: &Value, _: &Value) -> Result<()> {
        Err(Error::new("permission_denied", "Unavailable."))
    }
    fn read(&mut self, _: &Value, _: &Value, _: &str, _: &Value) -> Result<Observation> {
        self.reads += 1;
        if self.offline {
            return Err(Error::new("unavailable_value", "Endpoint unavailable."));
        }
        let key = if self.foreign { "other" } else { "site:1" };
        let title = if self.remote_edit {
            "Changed again"
        } else {
            "Transferred"
        };
        let cells = cells_from_values(
            &json!({"title":title,"description":"<b>Public</b>\nMore","cover":null}),
        );
        let mut snapshot = metadata_snapshot(self, key, &cells, None)?;
        if self.damaged {
            snapshot["fields"]["title"]["value"] = json!("forged");
        }
        let read = json!({"readable":true,"writable":false,"clearable":false});
        let capabilities =
            json!({"revision":"r1","fields":{"title":read,"description":read},"automatic":true});
        Ok(Observation {
            snapshot,
            capabilities,
        })
    }
}
fn run(host: &mut Port, c: &Value, state: &Value, operation: &str, body: Value) -> Result<Plan> {
    execute(host, c, state, &empty_graph(), "owner", operation, &body)
}
fn preview(host: &mut Port) -> Plan {
    let initial = run(host, &original(), &empty_state(), "initialize", json!({})).unwrap();
    let key = &initial.state["connections"][0]["id"];
    run(
        host,
        &original(),
        &initial.state,
        "configure-preview",
        json!({"connectionId":key,"role":"SOURCE","fields":["title","description"]}),
    )
    .unwrap()
}
#[test]
fn boundary_rejects_wrong_scope_before_any_read_or_allocation() {
    let mut host = Port::default();
    for name in ["tenantId", "creatorId", "cellId"] {
        let mut c = original();
        c[name] = json!("unrelated");
        assert_eq!(
            run(
                &mut host,
                &c,
                &empty_state(),
                "relate",
                json!({"endpointIdentity":"site:1"})
            )
            .err()
            .unwrap()
            .code,
            "permission_denied"
        );
    }
    assert_eq!(host.reads, 0);
    assert_eq!(host.ids, 0);
}
#[test]
fn existing_links_are_related_only_and_keep_public_metadata() {
    let mut host = Port::default();
    let state = run(
        &mut host,
        &original(),
        &empty_state(),
        "initialize",
        json!({}),
    )
    .unwrap()
    .state;
    assert_eq!(state["connections"].as_array().unwrap().len(), 1);
    assert_eq!(state["connections"][0]["role"], "RELATED");
    assert_eq!(state["connections"][0]["activated"], false);
    assert_eq!(
        state["published"]["native:tenant:album:site"]["values"]["title"],
        "Original"
    );
    assert_eq!(state["provenance"], json!([]));
    assert_eq!(
        state,
        run(&mut host, &original(), &state, "initialize", json!({}))
            .unwrap()
            .state
    );
    assert_eq!(host.reads, 0);
}
#[test]
fn partial_approval_continues_at_the_accepted_revision_only() {
    let mut host = Port::default();
    let p = preview(&mut host);
    assert!(p.graph.is_none() && p.collection.is_none());
    let review = json!({"proposalId":p.result_id,"fields":["title"],"applyInitial":true});
    let partial = run(&mut host, &original(), &p.state, "apply", review).unwrap();
    let updated = partial.collection.unwrap();
    assert_eq!(partial.expected_graph_revision, Some(0));
    assert_eq!(partial.state["proposals"][0]["state"], "PARTIAL");
    assert_eq!(partial.state["connections"][0]["activated"], false);
    assert_eq!(updated["title"], "Transferred");
    assert_eq!(updated["description"], "Unchanged");
    let resume = json!({"proposalId":p.result_id,"fields":["description"]});
    assert_eq!(
        run(
            &mut host,
            &original(),
            &partial.state,
            "apply",
            resume.clone()
        )
        .err()
        .unwrap()
        .code,
        "stale_revision"
    );
    let done = execute(
        &mut host,
        &updated,
        &partial.state,
        &partial.graph.unwrap(),
        "owner",
        "apply",
        &resume,
    )
    .unwrap();
    assert_eq!(done.state["proposals"][0]["state"], "APPLIED");
    assert_eq!(done.state["connections"][0]["activated"], true);
    assert_eq!(done.state["executions"][1]["attempt"], 2);
    let final_c = done.collection.unwrap();
    assert_eq!(final_c["publicMetadata"], native_metadata(&original()));
    assert!(!final_c["description"].as_str().unwrap().contains("<b>"));
    assert!(run(&mut host, &final_c, &done.state, "apply", resume).is_err());
}
#[test]
fn revoked_authority_and_remote_edits_never_consume_the_review() {
    let mut host = Port::default();
    let p = preview(&mut host);
    let apply = json!({"proposalId":p.result_id,"applyInitial":true});
    host.permissions_lost = true;
    assert_eq!(
        run(&mut host, &original(), &p.state, "apply", apply.clone())
            .err()
            .unwrap()
            .code,
        "permission_denied"
    );
    assert_eq!(host.reads, 1);
    host.permissions_lost = false;
    host.remote_edit = true;
    assert_eq!(
        run(&mut host, &original(), &p.state, "apply", apply)
            .err()
            .unwrap()
            .code,
        "stale_revision"
    );
    assert!(p.state["executions"].as_array().unwrap().is_empty());
}
#[test]
fn endpoint_and_observation_hash_must_match() {
    for foreign in [false, true] {
        let mut host = Port {
            foreign,
            damaged: !foreign,
            ..Default::default()
        };
        let error = run(
            &mut host,
            &original(),
            &empty_state(),
            "relate",
            json!({"endpointIdentity":"site:1"}),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "stale_revision");
    }
}
#[test]
fn stopping_management_works_without_an_adapter() {
    let mut host = Port::default();
    let p = preview(&mut host);
    let first = run(
        &mut host,
        &original(),
        &p.state,
        "apply",
        json!({"proposalId":p.result_id}),
    )
    .unwrap();
    let calls = host.reads;
    host.offline = true;
    let graph = first.graph.unwrap();
    let stop = execute(
        &mut host,
        &original(),
        &first.state,
        &graph,
        "owner",
        "configure-preview",
        &json!({"connectionId":first.state["connections"][0]["id"],"role":"RELATED"}),
    )
    .unwrap();
    let done = execute(
        &mut host,
        &original(),
        &stop.state,
        &graph,
        "owner",
        "apply",
        &json!({"proposalId":stop.result_id}),
    )
    .unwrap();
    assert_eq!(done.graph.unwrap()["routes"], json!([]));
    assert_eq!(done.state["connections"][0]["role"], "RELATED");
    assert_eq!(host.reads, calls);
}
#[test]
fn corrupt_stored_state_does_not_select_another_command() {
    let mut host = Port::default();
    let p = preview(&mut host);
    let apply = json!({"proposalId":p.result_id,"applyInitial":true});
    for name in ["proposals", "connections"] {
        let mut state = p.state.clone();
        let first = state[name][0].clone();
        state[name].as_array_mut().unwrap().push(first);
        assert!(run(&mut host, &original(), &state, "apply", apply.clone()).is_err());
    }
    let mut state = p.state.clone();
    state["proposals"][0]["configuration"]["endpoint"]["identity"] = json!("other");
    assert!(run(&mut host, &original(), &state, "apply", apply).is_err());
}

#[test]
fn profile_edits_preserve_published_values_without_adopting_legacy_routes() {
    let mut host = Port::default();
    let mut before = original();
    before["publicMetadata"] = json!({"title":"Published","description":null,"cover":null});
    before["metadataRevision"] = json!(9);
    let first = prepare_native_edit(
        &mut host,
        &before,
        &empty_state(),
        "owner",
        &json!({"title":"Private draft"}),
    )
    .unwrap()
    .unwrap();
    let next = first.collection.unwrap();
    assert_eq!(next["revision"], 6);
    assert_eq!(next["metadataRevision"], 10);
    assert_eq!(next["publicMetadata"], before["publicMetadata"]);
    assert_eq!(first.state["revision"], 0);
    assert_eq!(
        first.state["published"]["native:tenant:album:site"]["values"],
        before["publicMetadata"]
    );
    assert_eq!(
        first.state["published"]["native:tenant:album:site"]["nativeRevision"],
        9
    );
    assert_eq!(first.state["connections"], json!([]));
    assert!(first.state.get("legacyMigrated").is_none());
    assert_eq!(first.state["audit"][0]["event"], "metadata.native.edited");
    assert_eq!(first.state["audit"][0]["nativeRevision"], 10);
    assert_eq!(first.state["audit"][0]["actorId"], "owner");
    assert!(first.graph.is_none() && first.expected_graph_revision.is_none());
    assert_eq!(host.reads, 0);
    let again = prepare_native_edit(
        &mut host,
        &next,
        &first.state,
        "owner",
        &json!({"description":"<b>Edited</b>"}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(again.state["published"], first.state["published"]);
    assert_eq!(again.collection.unwrap()["metadataRevision"], 11);
}

fn active_link(role: &str, owner: &str) -> Value {
    let mut data = empty_state();
    data["connections"] = json!([{"id":"route","actorId":owner,"endpoint":ep(),"role":role,"fields":["title"],
       "policy":"REVIEW","activated":true,"lifecycle":"ACTIVE","revision":1,"baseline":{},"overrides":{},"rejected":{}}]);
    data
}

#[test]
fn native_fields_check_actual_changes_before_observation() {
    let mut host = Port::default();
    let mut source = active_link("SOURCE", "owner");
    source["connections"][0]["lifecycle"] = json!("PAUSED");
    source["connections"][0]["activated"] = json!(false);
    assert!(
        prepare_native_edit(
            &mut host,
            &original(),
            &source,
            "owner",
            &json!({"title":"Original"})
        )
        .unwrap()
        .is_none()
    );
    let denied = prepare_native_edit(
        &mut host,
        &original(),
        &source,
        "owner",
        &json!({"title":"Different"}),
    )
    .err()
    .unwrap();
    assert_eq!(denied.code, "invalid_request");
    let patch = json!({"description":"New","title":"Original"});
    let changed = prepare_native_edit(&mut host, &original(), &source, "owner", &patch)
        .unwrap()
        .unwrap();
    let next = changed.collection.unwrap();
    assert_eq!(next["publicMetadata"], native_metadata(&original()));
    assert_eq!(next["description"], "New");
    assert_eq!(next["metadataRevision"], 1);
    assert_eq!(source["audit"], json!([]));
    assert_eq!(host.reads, 0);
}

#[test]
fn edits_observe_only_eligible_destinations_and_preserve_blocked_reviews() {
    let mut host = Port::default();
    let patch = json!({"title":"Edited"});
    let edit = |h: &mut Port, state: &Value| {
        prepare_native_edit(h, &original(), state, "owner", &patch)
            .unwrap()
            .unwrap()
    };
    let mut state = active_link("DESTINATION", "owner");
    let review = edit(&mut host, &state);
    assert_eq!(host.reads, 1);
    assert_eq!(review.state["snapshots"].as_array().unwrap().len(), 1);
    assert_eq!(review.state["proposals"][0]["state"], "BLOCKED");
    assert_eq!(review.state["proposals"][0]["nativeRevision"], 1);
    assert_eq!(review.state["executions"], json!([]));
    host.offline = true;
    let failure = edit(&mut host, &state);
    assert_eq!(host.reads, 2);
    assert_eq!(
        failure.state["audit"][0]["event"],
        "metadata.destination.blocked"
    );
    assert_eq!(failure.state["audit"][1]["event"], "metadata.native.edited");
    assert_eq!(
        failure.state["connections"][0]["attention"],
        "Endpoint unavailable."
    );
    state["connections"][0]["policy"] = json!("ON_REQUEST");
    assert_eq!(edit(&mut host, &state).state["snapshots"], json!([]));
    let revoked = edit(&mut host, &active_link("DESTINATION", "former"));
    assert_eq!(revoked.state["connections"][0]["lifecycle"], "PAUSED");
    assert_eq!(host.reads, 2);
}

#[test]
fn local_edits_cannot_restore_or_reactivate_publishing() {
    let mut host = Port::default();
    let patch = json!({"title":"Changed"});
    let mut before = original();
    before["managementState"] = json!("archived");
    let active = active_link("DESTINATION", "owner");
    assert!(prepare_native_edit(&mut host, &before, &active, "owner", &patch).is_err());
    let mut paused = active.clone();
    paused["connections"][0]["lifecycle"] = json!("PAUSED");
    paused["connections"][0]["activated"] = json!(false);
    let local = prepare_native_edit(&mut host, &before, &paused, "owner", &patch)
        .unwrap()
        .unwrap();
    assert_eq!(local.collection.unwrap()["managementState"], "archived");
    assert_eq!(local.state["connections"], paused["connections"]);
    assert!(run(&mut host, &before, &paused, "initialize", json!({})).is_err());
    before["status"] = json!("deleted");
    assert!(prepare_native_edit(&mut host, &before, &paused, "owner", &patch).is_err());
    assert_eq!(host.reads, 0);
}

#[test]
fn profile_scope_and_patch_validation_precede_destination_reads() {
    let mut host = Port::default();
    let state = active_link("DESTINATION", "owner");
    for field in ["creatorId", "tenantId", "cellId"] {
        let mut c = original();
        c[field] = json!("foreign");
        assert!(
            prepare_native_edit(&mut host, &c, &state, "owner", &json!({"title":"Other"})).is_err()
        );
    }
    assert!(
        prepare_native_edit(
            &mut host,
            &original(),
            &state,
            "stranger",
            &json!({"title":"Other"})
        )
        .is_err()
    );
    for patch in [
        json!({"title":" "}),
        json!({"description":false}),
        json!({"actorId":"owner"}),
        json!({"cover":{"kind":"asset","assetId":""}}),
    ] {
        assert!(prepare_native_edit(&mut host, &original(), &state, "owner", &patch).is_err());
    }
    assert_eq!((host.reads, host.ids), (0, 0));
}
