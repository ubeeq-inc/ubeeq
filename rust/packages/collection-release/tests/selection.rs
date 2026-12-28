use serde_json::{Value, json};
use ubeeq_collection_release::{
    capture::{Inventory, Scope, Website},
    manifest, observations,
    plans::PlanError,
    selection::{Proposal, Reviewed},
};
use ubeeq_runtime_contracts::identity::fingerprint;

fn base() -> Value {
    json!({
        "collection":{"tenantId":"t","creatorId":"c","collectionId":"list","revision":3},
        "works":[{"tenantId":"t","creatorId":"c","workId":"a","revision":2}],
        "organization":{"revision":8,"publications":[{"collectionId":"list","destination":"local",
            "revision":4,"release":"scheduled","scope":"selected","audience":"public",
            "releasedWorkIds":[],"selectedWorkIds":[]}]},
        "publications":[{"tenantId":"t","creatorId":"c","workId":"a","publicationId":"copy","destination":"local","status":"draft"}],
        "input":{"workIds":["a"],"selectedDestinations":[{"workId":"a","destination":"local","publicationId":"copy"}],
        "sourceOperations":[{"kind":"native","visibility":"unlisted","workIds":["a"],"rowKeys":["first"],"internal":"discard"}]}
    })
}
fn scope<'a>(collection: &'a Value, aliases: &'a [String]) -> Scope<'a> {
    Scope {
        tenant: "t",
        creator: "c",
        collection,
        native_provider: "local",
        native_destinations: aliases,
    }
}
fn prepare(v: &Value) -> Result<(Proposal, Reviewed), PlanError> {
    let input = &v["input"];
    let aliases = ["local".into(), "feed".into()];
    let proposal = scope(&v["collection"], &aliases).propose(&v["organization"], input)?;
    let list = |name: &str| v[name].as_array().into_iter().flatten().collect::<Vec<_>>();
    let sites = list("sites")
        .into_iter()
        .map(|s| Website {
            destination: s["id"].as_str().unwrap(),
            gallery: &s["gallery"],
            records: observations::Website {
                target: &s["target"],
                attempt: None,
                intent: None,
                plan: None,
                snapshot: None,
            },
        })
        .collect::<Vec<_>>();
    let result = scope(&proposal.collection, &aliases).review(
        input,
        Inventory {
            works: &list("works"),
            publications: &list("publications"),
            organization: &proposal.organization,
            websites: &sites,
            forums: &list("forums"),
            accounts: &list("accounts"),
            remote_publications: &list("remote"),
        },
    )?;
    manifest::prepare(
        &json!({"tenantId":"t","creatorId":"c","collectionId":"list","releaseId":"r","generation":1,"requirements":result.requirements}),
    )?;
    Ok((proposal, result))
}
fn failure(v: &Value) -> &'static str {
    prepare(v).unwrap_err().code
}
#[test]
fn advances_only_the_selected_native_destination() {
    let mut v = base();
    let publication = &v["organization"]["publications"][0];
    let mut rows = vec![publication.clone()];
    for (key, value) in [
        ("release", "draft"),
        ("collectionId", "other"),
        ("destination", "another"),
    ] {
        let mut other = publication.clone();
        other[key] = json!(value);
        rows.push(other);
    }
    v["organization"]["publications"] = json!(rows);
    v["input"]["selectedDestinations"][0]["destination"] = json!("feed");
    let (change, review) = prepare(&v).unwrap();
    assert_eq!(change.collection["revision"], 4);
    assert_eq!(change.organization["revision"], 9);
    let next = change.organization["publications"].as_array().unwrap();
    assert_eq!(next[0]["revision"], 5);
    assert_eq!(next[0]["releasedWorkIds"], json!(["a"]));
    assert_eq!(next[0]["selectedWorkIds"], json!(["a"]));
    assert_eq!(&next[1..], &rows[1..]);
    assert_eq!(
        v["organization"]["publications"][0]["releasedWorkIds"],
        json!([])
    );
    assert_eq!(review.requirements[0]["required"], true);
    assert_eq!(review.requirements[0]["collectionRevision"], "5");
    assert_eq!(
        review.operations,
        vec![json!({"kind":"native","visibility":"unlisted","workIds":["a"],"rowKeys":["first"]})]
    );
    v["collection"] = change.collection;
    v["organization"] = change.organization;
    let (another, again) = prepare(&v).unwrap();
    assert_eq!(another.organization["publications"][0]["revision"], 5);
    assert_eq!(again, review);
}

#[test]
fn work_and_destination_must_both_be_in_the_reviewed_scope() {
    let mut v = base();
    v["organization"]["publications"][0]["releasedWorkIds"] = json!(["a"]);
    v["organization"]["publications"][0]["selectedWorkIds"] = json!(["a"]);
    v["input"]["selectedDestinations"] = json!([]);
    assert_eq!(failure(&v), "INVALID_INPUT");
    v["input"]["sourceOperations"] = json!([]);
    assert_eq!(prepare(&v).unwrap().1.requirements[0]["required"], false);
    v["input"]
        .as_object_mut()
        .unwrap()
        .remove("selectedDestinations");
    assert_eq!(prepare(&v).unwrap().1.requirements[0]["required"], true);
    for path in [
        "/input/selectedDestinations/0/workId",
        "/input/selectedDestinations/0/publicationId",
        "/works/0/creatorId",
        "/works/0/tenantId",
        "/works/0/workId",
        "/collection/creatorId",
        "/collection/tenantId",
    ] {
        let mut v = base();
        *v.pointer_mut(path).unwrap() = json!("foreign");
        assert_eq!(failure(&v), "SOURCE_CHANGED", "{path}");
    }
    for path in [
        "/collection/revision",
        "/organization/revision",
        "/organization/publications/0/revision",
    ] {
        let mut v = base();
        *v.pointer_mut(path).unwrap() = json!(9_007_199_254_740_991u64);
        assert_eq!(failure(&v), "SOURCE_CHANGED");
    }
    let mut v = base();
    v["works"][0]["status"] = json!("deleted");
    assert_eq!(failure(&v), "SOURCE_CHANGED");
}

#[test]
fn delegation_requires_one_owner_and_explicit_supported_actions() {
    let mut v = base();
    v["works"][0]["fieldMetadata"] = json!({});
    assert_eq!(failure(&v), "REVIEW_REQUIRED");
    for (field, invalid) in [
        ("kind", json!("other")),
        ("visibility", json!("private")),
        ("workIds", json!([])),
        ("workIds", json!(["a", "a"])),
        ("workIds", json!(["f"])),
        ("rowKeys", json!(["x", "x"])),
        ("rowKeys", json!([])),
        ("rowKeys", json!(["x".repeat(501)])),
    ] {
        let mut v = base();
        v["input"]["sourceOperations"][0][field] = invalid;
        assert_eq!(failure(&v), "INVALID_INPUT", "{field}");
    }
    let mut v = base();
    let mut copy = v["input"]["sourceOperations"][0].clone();
    copy["rowKeys"] = json!(["second"]);
    v["input"]["sourceOperations"]
        .as_array_mut()
        .unwrap()
        .push(copy);
    assert_eq!(failure(&v), "INVALID_INPUT");
    v["input"]["selectedDestinations"] = Value::Null;
    assert_eq!(failure(&v), "INVALID_INPUT");
    v["input"]["selectedDestinations"] = json!(vec![Value::Null; 10_001]);
    assert_eq!(failure(&v), "INVALID_INPUT");
}

fn site() -> Value {
    let mut v = base();
    v["collection"]["websiteConnections"] = json!([{"destinationId":"gallery-choice"}]);
    v["sites"] = json!([{"id":"gallery-choice",
        "target":{"id":"hosting","accountId":"acct","websiteId":"web","workspaceId":"owner"},
        "gallery":{"id":"g","kind":"works","publicationIds":[],"access":"public"}
    }]);
    let id = format!(
        "website-work-{}",
        fingerprint(&json!(["t", "a", "gallery-choice"]))
    );
    v["input"]["selectedDestinations"] = json!([{"workId":"a","destination":"website","integrationAccountId":"gallery-choice","publicationId":id}]);
    v["input"]["sourceOperations"] = json!([{"kind":"website","workIds":["a"],"rowKeys":["r"],"review":{
        "ownerId":"owner","websiteId":"web","planId":"plan","fingerprint":"digest","publicationIds":[id],"internal":"discard"
    }}]);
    v
}
#[test]
fn site_ownership_and_every_publication_must_match() {
    let v = site();
    let result = prepare(&v).unwrap().1;
    assert_eq!(result.requirements[0]["kind"], "website");
    assert_eq!(result.requirements[0]["required"], true);
    assert!(result.operations[0]["review"].get("internal").is_none());
    for name in ["ownerId", "websiteId", "fingerprint", "planId"] {
        let mut v = site();
        v["input"]["sourceOperations"][0]["review"][name] =
            if name == "ownerId" || name == "websiteId" {
                json!("other")
            } else {
                json!("")
            };
        assert_eq!(failure(&v), "INVALID_INPUT");
    }
    let mut v = site();
    v["input"]["sourceOperations"][0]["review"]["publicationIds"]
        .as_array_mut()
        .unwrap()
        .push(json!("other"));
    assert_eq!(failure(&v), "INVALID_INPUT");
    let mut v = site();
    v["input"]["selectedDestinations"][0]["integrationAccountId"] =
        json!("different-site-same-gallery");
    assert_eq!(failure(&v), "SOURCE_CHANGED");
}

#[test]
fn forum_is_bound_to_the_exact_stored_installation() {
    let mut v = base();
    v["collection"]["discordConnections"] = json!([{"destinationId":"forum"}]);
    v["forums"] = json!([{"provider":"discord","creatorIdentityId":"c","channelType":15,"communityDestinationId":"forum",
       "communityInstallationId":"server","remoteChannelId":"channel"}]);
    v["input"]["selectedDestinations"] = json!([{"workId":"a","destination":"discord","integrationAccountId":"forum","publicationId":"thread:work:a"}]);
    v["input"]["sourceOperations"] = json!([]);
    let rows = prepare(&v).unwrap().1.requirements;
    assert_eq!(rows[0]["kind"], "collection_forum");
    assert_eq!(rows[0]["required"], true);
    v["forums"][0]["creatorIdentityId"] = json!("other");
    assert_eq!(failure(&v), "SOURCE_CHANGED");
}

#[test]
fn unknown_adapter_has_a_stable_hold_but_no_dispatch() {
    let mut v = base();
    let choice = json!({"workId":"a","destination":"external","integrationAccountId":"account"});
    v["input"]["selectedDestinations"] = json!([choice]);
    assert_eq!(failure(&v), "INVALID_INPUT");
    v["input"]["sourceOperations"] = json!([]);
    let rows = prepare(&v).unwrap().1.requirements;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["kind"], "adapter");
    assert_eq!(rows[0]["required"], true);
    assert_eq!(
        rows[0]["publicationId"],
        format!("unverified:{}", fingerprint(&choice))
    );
    assert_eq!(rows[0]["audience"], "unknown");
    assert_eq!(rows, prepare(&v).unwrap().1.requirements);
}

#[test]
fn gallery_choices_match_both_the_connection_and_copy() {
    let mut v = base();
    v["organization"]["mappings"] = json!([{"id":"m","enabled":true,"accountId":"acct","collectionId":"list","scope":"selected",
        "selections":[{"workId":"a","publicationId":"chosen"}],"remoteGalleryId":"folder","audience":"public","generation":3}]);
    v["accounts"] = json!([{"externalAccountId":"acct","externalUserId":"owner","platform":"art"}]);
    v["input"]["selectedDestinations"] = json!([{"workId":"a","destination":"art","integrationAccountId":"acct","publicationId":"chosen"}]);
    v["input"]["sourceOperations"] = json!([]);
    let rows = prepare(&v).unwrap().1.requirements;
    assert_eq!(rows[0]["required"], true);
    assert_eq!(rows[0]["kind"], "external_gallery");
    v["input"]["selectedDestinations"][0]["publicationId"] = json!("other");
    assert_eq!(failure(&v), "SOURCE_CHANGED");
    v["input"]["selectedDestinations"][0]["integrationAccountId"] = json!("unknown");
    let rows = prepare(&v).unwrap().1.requirements;
    assert_eq!(rows[0]["required"], false);
    assert_eq!(rows[1]["kind"], "adapter");
    assert_eq!(rows[1]["required"], true);
}

#[test]
fn a_channel_without_a_forum_binding_requires_independent_evidence() {
    let mut v = base();
    v["input"]["selectedDestinations"] =
        json!([{"workId":"a","destination":"discord","integrationAccountId":"channel"}]);
    v["input"]["sourceOperations"] = json!([]);
    let rows = prepare(&v).unwrap().1.requirements;
    assert_eq!(rows[0]["kind"], "adapter");
    assert_eq!(rows[0]["required"], true);
}
