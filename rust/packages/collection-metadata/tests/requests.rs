use serde_json::{Value, json};
use ubeeq_collection_metadata::{service::requests::Decision, service::*, *};
#[path = "../examples/support/mod.rs"]
mod support;
use support::Fixture;

fn config() -> Value {
    let ep = import::platform_identity("feed", "remote", "abc");
    let endpoint = json!({"accountId":"account","identity":ep,"kind":"platform","platform":"feed",
        "remoteAccountId":"remote","remoteCollectionId":"abc","title":"News"});
    let fields =
        cells_from_values(&json!({"title":"Account title","description":"A\nB","cover":null}));
    let read = json!({"readable":true});
    let caps = json!({"revision":"v1","fields":{"title":read,"description":read,"cover":read},"automatic":false});
    json!({"case":3,"galleryId":"item","gallery":endpoint,"endpoints":[endpoint],"remote":{ep:{"fields":fields,"capabilities":caps}}})
}
fn fixture(config: &Value) -> Fixture<'_> {
    Fixture {
        config,
        sequence: 0,
        reads: 0,
    }
}
fn collection() -> Value {
    json!({"tenantId":"space","creatorId":"author","collectionId":"c","cellId":"home",
        "title":"My collection","revision":3,"metadataRevision":2,"status":"draft"})
}
fn rejected<T>(res: Result<T>, code: &str) -> Error {
    let error = res.err().expect("expected rejection");
    assert_eq!(error.code, code, "{}", error.message);
    error
}
fn commit(res: Result<Decision>) -> Plan {
    let Decision::Commit(p) = res.unwrap() else {
        panic!("expected fresh plan")
    };
    *p
}
#[test]
fn command_keys_and_error_mapping() {
    let key = "🦀".repeat(100);
    requests::Request::parse("apply", Some(&key), &Value::Null).unwrap();
    for (header, body) in [
        (None, json!({})),
        (Some(""), json!({})),
        (None, json!({"idempotencyKey":12})),
        (None, json!({"idempotencyKey":format!("{key}a")})),
        (Some("id"), json!([])),
    ] {
        let err = rejected(
            requests::Request::parse("apply", header, &body),
            "invalid_request",
        );
        assert_eq!(requests::response_status(&err), 400);
    }
    for (code, status) in [
        ("permission_denied", 403),
        ("remote_conflict", 409),
        ("route_paused", 409),
        ("unsupported_field", 400),
        ("unavailable_value", 400),
    ] {
        assert_eq!(requests::response_status(&Error::new(code, "")), status);
    }
}
#[test]
fn current_actor_can_replay_without_repeating_the_command() {
    let cfg = config();
    let mut host = fixture(&cfg);
    let c = collection();
    let original = empty_state();
    let body = json!({"expectedRevision":0,"expectedNativeRevision":2,"idempotencyKey":"body","endpointIdentity":cfg["gallery"]["identity"]});
    let request = requests::Request::parse("relate", Some("header"), &body).unwrap();
    let run = |host: &mut Fixture<'_>, state: &Value, actor: &str| {
        request.decide(host, &c, state, &empty_graph(), actor)
    };
    let p = commit(run(&mut host, &original, "editor"));
    assert_eq!(original, empty_state());
    assert_eq!(p.state["commands"][0]["id"], "header");
    assert_eq!(host.reads, 1);
    let Decision::Replay { result_id } = run(&mut host, &p.state, "editor").unwrap() else {
        panic!()
    };
    assert_eq!(result_id, p.result_id);
    rejected(run(&mut host, &p.state, "owner"), "permission_denied");
    let changed = requests::Request::parse("apply", Some("header"), &body).unwrap();
    rejected(
        changed.decide(&mut host, &c, &p.state, &empty_graph(), "editor"),
        "invalid_request",
    );
    let mut history = p.state;
    history["commands"][0]
        .as_object_mut()
        .unwrap()
        .remove("actorId");
    assert!(matches!(
        run(&mut host, &history, "owner"),
        Ok(Decision::Replay { .. })
    ));
    let first = history["commands"][0].clone();
    history["commands"].as_array_mut().unwrap().push(first);
    rejected(run(&mut host, &history, "editor"), "stale_revision");
    assert_eq!(host.reads, 1);
}
#[test]
fn blocked_attempt_uses_a_fresh_read_and_leaves_audit_evidence() {
    let cfg = config();
    let mut host = fixture(&cfg);
    let c = collection();
    let mut state = empty_state();
    state["revision"] = json!(5);
    state["proposals"] = json!([{"id":"p","state":"PARTIAL","outcomes":{"title":"APPLIED"},"changes":[],
      "attempts":1,"connectionId":"link","idempotencyKey":"first"}]);
    let request = requests::Request::parse(
        "apply",
        None,
        &json!({"proposalId":"p","idempotencyKey":"action"}),
    )
    .unwrap();
    let failure = rejected(
        request.decide(&mut host, &c, &state, &empty_graph(), "editor"),
        "stale_revision",
    );
    let p = request
        .blocked(&mut host, &c, &state, "editor", &failure)
        .unwrap()
        .unwrap();
    assert_eq!(p.state["revision"], 6);
    assert_eq!(p.state["proposals"][0]["state"], "BLOCKED");
    assert_eq!(p.state["executions"][0]["attempt"], 2);
    assert_eq!(p.state["executions"][0]["outcomes"]["title"], "APPLIED");
    assert_eq!(p.state["executions"][0]["idempotencyKey"], "first");
    assert_eq!(p.state["audit"][0]["outcome"], "stale_revision");
    assert_eq!(p.state["commands"], json!([]));
    assert_eq!(state["proposals"][0]["attempts"], 1);
    rejected(
        request.blocked(&mut host, &c, &state, "viewer", &failure),
        "permission_denied",
    );
    assert!(
        request
            .blocked(
                &mut host,
                &c,
                &state,
                "editor",
                &Error::new("invalid_request", "")
            )
            .unwrap()
            .is_none()
    );
    state["commands"] = json!([{"id":"action"}]);
    assert!(
        request
            .blocked(&mut host, &c, &state, "editor", &failure)
            .unwrap()
            .is_none()
    );
    state["commands"] = json!([]);
    state["proposals"][0]["state"] = json!("APPLIED");
    assert!(
        request
            .blocked(&mut host, &c, &state, "editor", &failure)
            .unwrap()
            .is_none()
    );
}
#[test]
fn private_view_only_resolves_permitted_native_covers_and_summary_counts() {
    let mut cfg = config();
    let mut c = collection();
    c["coverImage"] = json!({"renditionKeys":{"desktop":"approved"}});
    let mut state = empty_state();
    let link = json!({"id":"link","lifecycle":"PAUSED","role":"RELATED","revision":1,"fields":[],
        "actorId":"editor","latestSnapshotId":"old","endpoint":cfg["gallery"],
        "rejected":{},"baseline":{},"overrides":{},"activated":false});
    let mut other = link.clone();
    other["id"] = json!("other");
    other["lifecycle"] = json!("DETACHED");
    state["connections"] = json!([link, other]);
    let cover = |k: &str, src: &str| json!({"available":true,"value":{"kind":k,"image":{"renditionKeys":{"desktop":src}}}});
    state["snapshots"] = json!([
        {"id":"old","observedAt":"2026-05-01T13:29:45Z","fields":{"cover":cover("native","approved")}},
        {"id":"remote","fields":{"cover":cover("remote","approved")}},
        {"id":"other","fields":{"cover":cover("native","other")}}
    ]);
    state["executions"] = json!([{"connectionId":"link","state":"FAILED","attempt":3},{"connectionId":"other","state":"APPLIED"}]);
    state["proposals"] = json!([{"id":"p","connectionId":"link","state":"BLOCKED","attempts":0,"changes":[],"outcomes":{},"createdAt":"2026-05-01T12:30:00.001Z"}]);
    cfg["rejectEndpoint"] = cfg["gallery"]["identity"].clone();
    let host = fixture(&cfg);
    let out = view::render(&host, &c, &state, "editor", None).unwrap();
    assert_eq!(
        out["telemetry"],
        json!([{"connectionId":"link","observationLagMs":15000,"oldestProposalAgeMs":3599999,
         "successfulExecutions":0,"failedExecutions":1,"conflicts":1,"retries":1,"paused":true}])
    );
    assert_eq!(out["capabilities"], json!({"link":{"reason":"Reconnect."}}));
    assert_eq!(
        out["coverPreviews"],
        json!({"native":"https://preview.invalid/approved","old":"https://preview.invalid/approved"})
    );
    for key in ["tenantId", "creatorId", "cellId"] {
        let mut foreign = c.clone();
        foreign[key] = json!("elsewhere");
        rejected(
            view::render(&host, &foreign, &state, "editor", None),
            "permission_denied",
        );
    }
    state["proposals"][0]["createdAt"] = json!("unavailable");
    let stale = view::render(&host, &c, &state, "editor", None).unwrap();
    assert_eq!(stale["telemetry"][0]["oldestProposalAgeMs"], Value::Null);
}

const KEY: &[u8] = b"local-fixture-only";
fn issue(cfg: &Value) -> Value {
    let view = import::preview(
        &mut fixture(cfg),
        "editor",
        &json!({"accountId":"account","galleryId":"item"}),
        KEY,
    )
    .unwrap();
    json!({"reviewToken":view["reviewToken"],"fields":["title","description"],"keepManaged":true,"idempotencyKey":"key"})
}
fn attempt(cfg: &Value, actor: &str, body: &Value, secret: &[u8]) -> (Result<Decision>, usize) {
    let mut host = fixture(cfg);
    host.sequence = 100;
    let res = import::Request::parse(None, body).unwrap().decide(
        &mut host,
        actor,
        None,
        &empty_state(),
        &empty_graph(),
        secret,
    );
    (res, host.reads)
}
#[test]
fn private_reviews_bind_scope_actor_expiry_and_dedicated_key() {
    let cfg = config();
    let body = issue(&cfg);
    let no_reads = |config: &Value, who: &str, input: &Value, key: &[u8], code: &str| {
        let (result, count) = attempt(config, who, input, key);
        let err = rejected(result, code);
        assert!(!err.message.contains(input["reviewToken"].as_str().unwrap()));
        assert_eq!(count, 0);
    };
    for key in ["cell", "creator", "tenant"] {
        let mut changed = cfg.clone();
        changed[key] = json!("different");
        no_reads(&changed, "editor", &body, KEY, "stale_revision");
    }
    no_reads(&cfg, "owner", &body, KEY, "stale_revision");
    no_reads(&cfg, "viewer", &body, KEY, "permission_denied");
    no_reads(&cfg, "editor", &body, b"", "unsupported_field");
    no_reads(&cfg, "editor", &body, b"rotated", "invalid_request");
    for t in ["2026-05-01T13:34:00.001Z", "2026-05-01T13:29:59Z"] {
        let mut changed = cfg.clone();
        changed["now"] = json!(t);
        no_reads(&changed, "editor", &body, KEY, "stale_revision");
    }
    let mut current = cfg.clone();
    current["now"] = json!("2026-05-01T13:34:00Z");
    let _ = commit(attempt(&current, "editor", &body, KEY).0);
    let mut tampered = body.clone();
    let token = body["reviewToken"].as_str().unwrap();
    for invalid in [
        "payload".into(),
        format!("{token}.other"),
        format!("X{token}"),
        "x".repeat(512 * 1024 + 1),
    ] {
        tampered["reviewToken"] = json!(invalid);
        no_reads(&cfg, "editor", &tampered, KEY, "invalid_request");
    }
    let mut missing = cfg.clone();
    missing["galleryId"] = json!("moved");
    no_reads(&missing, "editor", &body, KEY, "permission_denied");
    let mut new_owner = cfg.clone();
    new_owner["gallery"]["remoteAccountId"] = json!("other");
    new_owner["gallery"]["identity"] = json!(import::platform_identity("feed", "other", "abc"));
    no_reads(&new_owner, "editor", &body, KEY, "stale_revision");
}
#[test]
fn signed_import_rechecks_selected_fields_and_an_implicit_title() {
    let cfg = config();
    let body = issue(&cfg);
    let identity = cfg["gallery"]["identity"].as_str().unwrap();
    for (k, v, code) in [
        ("title", json!("Native instead"), "invalid_request"),
        ("fields", json!([]), "invalid_request"),
        ("policy", json!("AUTOMATIC"), "unsupported_field"),
        ("fields", json!(["content"]), "invalid_request"),
    ] {
        let mut edited = body.clone();
        edited[k] = v;
        rejected(attempt(&cfg, "editor", &edited, KEY).0, code);
    }
    let mut changed = cfg.clone();
    changed["remote"][identity]["fields"]["title"]["value"] = json!("Remote changed");
    rejected(attempt(&changed, "editor", &body, KEY).0, "stale_revision");
    let mut description_only = body.clone();
    description_only["fields"] = json!(["description"]);
    rejected(
        attempt(&changed, "editor", &description_only, KEY).0,
        "stale_revision",
    );
    description_only["title"] = json!("My replacement");
    let p = commit(attempt(&changed, "editor", &description_only, KEY).0);
    assert_eq!(p.collection.unwrap()["title"], "My replacement");
    changed["remote"][identity]["fields"]["description"] = json!({"available":false});
    rejected(
        attempt(&changed, "editor", &description_only, KEY).0,
        "unavailable_value",
    );
    let mut unreadable = cfg.clone();
    unreadable["remote"][identity]["capabilities"]["fields"]["description"]["readable"] =
        json!(false);
    rejected(
        attempt(&unreadable, "editor", &body, KEY).0,
        "unsupported_field",
    );
}
#[test]
fn duplicate_import_reuses_only_a_matching_authorized_receipt() {
    let cfg = config();
    let body = issue(&cfg);
    let p = commit(attempt(&cfg, "editor", &body, KEY).0);
    let c = p.collection.as_ref().unwrap();
    assert_eq!(c["status"], "draft");
    assert_eq!(c["visibility"], "private");
    assert_eq!(
        p.graph.as_ref().unwrap()["routes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(p.state["connections"][0]["policy"], "APPROVAL_REQUIRED");
    assert_eq!(
        p.state["provenance"][0]["snapshotId"],
        p.state["snapshots"][0]["id"]
    );
    let mut host = fixture(&cfg);
    let mut replay = |actor: &str, c: Option<&Value>, state: &Value, input: &Value| {
        import::Request::parse(None, input).unwrap().decide(
            &mut host,
            actor,
            c,
            state,
            &empty_graph(),
            b"",
        )
    };
    assert!(matches!(
        replay("editor", Some(c), &p.state, &body),
        Ok(Decision::Replay { .. })
    ));
    rejected(
        replay("owner", Some(c), &p.state, &body),
        "permission_denied",
    );
    rejected(replay("editor", None, &p.state, &body), "stale_revision");
    rejected(
        replay("editor", Some(c), &empty_state(), &body),
        "invalid_request",
    );
    let mut other = c.clone();
    other["collectionId"] = json!("other");
    rejected(
        replay("editor", Some(&other), &p.state, &body),
        "permission_denied",
    );
    let mut change = body.clone();
    change["keepManaged"] = json!(false);
    rejected(
        replay("editor", Some(c), &p.state, &change),
        "invalid_request",
    );
    assert_eq!(host.reads, 0);
}
