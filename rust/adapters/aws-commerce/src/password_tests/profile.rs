use super::*;
use ubeeq_commerce::member::session::{
    customer_profile::{Operation, Response, execute, http_limit},
    recovery::Actor,
};
fn run(repo: &mut Repo, op: Operation) -> Result<Response> {
    execute(
        repo,
        &Config {
            provider: "cognito",
            ..Default::default()
        },
        Actor::Member {
            user: "actor",
            credential: "keep.secret",
        },
        op,
        clock,
    )
}
fn customer() -> String {
    checksum(r#"["customer","subject"]"#)
}
fn setup() -> Repo {
    let (mut repo, _) = fixture(false);
    let id = customer();
    let rows = &mut repo.data["records"];
    rows["customer"][&id]["verifiedEmails"] = json!(["buyer@example.test"]);
    rows["customer"][&id]["discordUserId"] = json!("discord");
    for kind in [
        "login",
        "emailProof",
        "oauth",
        "purchase",
        "gift",
        "entitlement",
        "payment",
        "claim",
    ] {
        let row = json!({"id":"row","deploymentId":"tenant","ownerId":"seller","environment":"sandbox",
            "customerId":id,"subjectId":"subject","recipientEmail":"buyer@example.test",
            "purchaseId":"row","state":"active","benefit":{"type":"discord_role"}});
        rows[kind]["row"] = row.clone();
        rows[kind]["different"] = row;
        let other = &mut rows[kind]["different"];
        other["id"] = json!("different");
        other["subjectId"] = json!("another");
        other["purchaseId"] = json!("different");
        other["customerId"] = json!("unrelated");
    }
    rows["purchase"]["row"]["buyerEmail"] = json!("buyer@example.test");
    repo.data["uniques"] = json!({"session:ref":"keep","oauth:ref":"row","payment:ref":"row","claim:other":"different"});
    repo
}

#[test]
fn erasure_revokes_and_scrubs_only_the_bound_customer() {
    let mut repo = setup();
    let before = repo.data["records"].clone();
    assert_eq!(
        run(&mut repo, Operation::Read).unwrap(),
        Response::Body(before["customer"][customer()].clone())
    );
    assert_eq!(
        run(&mut repo, Operation::Erase).unwrap(),
        Response::Body(json!({"erased":true}))
    );
    let rows = &repo.data["records"];
    assert_eq!(rows["customer"][customer()]["verifiedEmails"], json!([]));
    assert!(rows["customer"][customer()].get("discordUserId").is_none());
    assert_eq!(rows["entitlement"]["row"]["state"], "revoked");
    assert_eq!(rows["gift"]["row"]["recipientEmail"], "erased");
    assert!(rows["purchase"]["row"].get("buyerEmail").is_none());
    assert_eq!(rows["payment"], before["payment"]);
    assert_eq!(rows["memberAccount"], before["memberAccount"]);
    assert_eq!(rows["session"], json!({}));
    for kind in ["claim", "emailProof", "oauth", "login"] {
        assert!(rows[kind].get("row").is_none());
    }
    for kind in [
        "claim",
        "emailProof",
        "oauth",
        "login",
        "purchase",
        "gift",
        "entitlement",
    ] {
        assert_eq!(rows[kind]["different"], before[kind]["different"]);
    }
    assert_eq!(
        repo.data["uniques"],
        json!({"payment:ref":"row","claim:other":"different"})
    );
    let audit = rows["audit"].as_object().unwrap().values().next().unwrap();
    assert_eq!(audit["action"], "customer.erase");
    assert_eq!(audit["resourceId"], customer());
    assert_eq!(rows["job"].as_object().unwrap().len(), 1);
    assert_eq!(
        run(&mut repo, Operation::Read),
        Err(Error::AuthenticationRequired)
    );
}

#[test]
fn unsettled_subscriptions_block_erasure_without_writes() {
    let mut repo = setup();
    repo.data["records"]["checkout"]["order"] = json!({"id":"order","customerId":customer(),
        "deploymentId":"tenant","ownerId":"seller","environment":"sandbox","billing":{"months":1}});
    let before = repo.data.clone();
    assert_eq!(
        run(&mut repo, Operation::Erase),
        Ok(Response::CancelSubscriptions)
    );
    assert_eq!(repo.data, before);
    repo.data["records"]["checkout"]["order"]["subscriptionState"] = json!("CANCELLED");
    assert!(matches!(
        run(&mut repo, Operation::Erase),
        Ok(Response::Body(_))
    ));
}
#[test]
fn role_retry_deduplicates_scope_and_limits_actions() {
    let mut repo = setup();
    let grants = &mut repo.data["records"]["entitlement"];
    grants["duplicate"] = grants["row"].clone();
    grants["duplicate"]["id"] = json!("duplicate");
    for _ in 0..10 {
        run(&mut repo, Operation::RetryDiscord).unwrap();
    }
    assert_eq!(
        run(&mut repo, Operation::RetryDiscord),
        Err(Error::RateLimited)
    );
    assert_eq!(repo.data["records"]["job"].as_object().unwrap().len(), 10);
}
#[test]
fn commerce_budget_preserves_the_hashed_source_window() {
    let mut repo = setup();
    let id = checksum(&json!(["rate", "commerce_http", checksum("192.0.2.1")]).to_string());
    http_limit(&mut repo, "192.0.2.1", clock).unwrap();
    repo.data["records"]["rate"][&id]["count"] = json!(299);
    http_limit(&mut repo, "192.0.2.1", clock).unwrap();
    assert_eq!(
        http_limit(&mut repo, "192.0.2.1", clock),
        Err(Error::RateLimited)
    );
    http_limit(&mut repo, "192.0.2.1", || {
        clock() + time::Duration::minutes(1)
    })
    .unwrap();
    assert_eq!(repo.data["records"]["rate"][id]["count"], 1);
}
