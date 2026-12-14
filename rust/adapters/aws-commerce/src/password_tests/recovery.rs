use super::*;
use ubeeq_commerce::member::session::recovery::{Actor, Command, execute};
fn customer_id() -> String {
    checksum(r#"["customer","subject"]"#)
}
fn setup() -> Repo {
    let (mut repo, _) = fixture(false);
    let rows = &mut repo.data["records"];
    rows["customer"][customer_id()]["verifiedEmails"] = json!([]);
    rows["purchase"]["p"] = json!({"id":"p","deploymentId":"tenant","ownerId":"seller","environment":"sandbox",
        "state":"active","buyerEmail":"buyer@example.test"});
    rows["entitlement"]["g"] = json!({"id":"g","deploymentId":"tenant","ownerId":"seller","environment":"sandbox",
        "purchaseId":"p","benefit":{"type":"discord_role"}});
    repo
}
fn run(repo: &mut Repo, cmd: Command) -> Result<Value> {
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
        cmd,
        clock,
        |_| "x".repeat(43),
    )
}
fn latest(repo: &Repo, kind: &str) -> String {
    repo.data["records"][kind]
        .as_object()
        .unwrap()
        .values()
        .find(|row| row["consumedAt"].is_null())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}
fn claim(id: &str) -> Command {
    Command::Claim {
        id: id.into(),
        token: "x".repeat(43),
    }
}
#[test]
fn recovery_and_claim_consume_once_and_transfer_atomically() {
    let mut repo = setup();
    run(&mut repo, Command::Begin("Buyer@Example.test".into())).unwrap();
    let proof = latest(&repo, "emailProof");
    let verify = || Command::Verify {
        id: proof.clone(),
        token: "x".repeat(43),
    };
    let row = &repo.data["records"]["emailProof"][&proof];
    assert_eq!(row["ownerId"], "subject");
    assert_eq!(row["expiresAt"], "2025-01-01T01:00:00.000Z");
    assert_eq!(run(&mut repo, verify()).unwrap(), json!({"verified":true}));
    assert_eq!(run(&mut repo, verify()), Err(Error::InvalidCredentials));
    run(&mut repo, Command::RecoverClaims).unwrap();
    let first = latest(&repo, "claim");
    run(&mut repo, Command::RecoverClaims).unwrap();
    assert_eq!(
        run(&mut repo, claim(&first)),
        Err(Error::InvalidCredentials)
    );
    let id = latest(&repo, "claim");
    assert_eq!(
        run(&mut repo, claim(&id)).unwrap(),
        json!({"purchaseId":"p"})
    );
    assert_eq!(run(&mut repo, claim(&id)), Err(Error::InvalidCredentials));
    let rows = &repo.data["records"];
    assert_eq!(rows["purchase"]["p"]["customerId"], customer_id());
    assert!(rows["purchase"]["p"].get("buyerEmail").is_none());
    assert_eq!(rows["entitlement"]["g"]["customerId"], customer_id());
    assert_eq!(rows["audit"].as_object().unwrap().len(), 3);
    assert_eq!(
        rows["job"]
            .as_object()
            .unwrap()
            .values()
            .filter(|j| j["kind"] == "discord")
            .count(),
        1
    );
    let rate = checksum(r#"["rate","claim","subject"]"#);
    assert_eq!(rows["rate"][rate]["count"], 3);
}
#[test]
fn foreign_claim_grant_and_unverified_buyer_cannot_move_ownership() {
    for case in ["foreign", "grant", "email", "expired", "revoked", "refund"] {
        let mut repo = setup();
        repo.data["records"]["customer"][customer_id()]["verifiedEmails"] =
            json!(["buyer@example.test"]);
        run(&mut repo, Command::RecoverClaims).unwrap();
        let id = latest(&repo, "claim");
        let rows = &mut repo.data["records"];
        match case {
            "foreign" => rows["claim"][&id]["ownerId"] = json!("another"),
            "grant" => rows["entitlement"]["g"]["customerId"] = json!("other"),
            "email" => rows["customer"][customer_id()]["verifiedEmails"] = json!([]),
            "expired" => rows["claim"][&id]["expiresAt"] = json!("2025-01-01T00:00:00Z"),
            "revoked" => rows["session"] = json!({}),
            _ => rows["purchase"]["p"]["state"] = json!("refunded"),
        }
        let before = rows.clone();
        assert!(run(&mut repo, claim(&id)).is_err(), "{case}");
        for kind in ["claim", "entitlement", "purchase", "job", "audit"] {
            assert_eq!(repo.data["records"][kind], before[kind], "{case}");
        }
    }
}
#[test]
fn verification_is_bound_to_the_original_customer_and_rate_window() {
    let mut repo = setup();
    for _ in 0..5 {
        run(&mut repo, Command::Begin("buyer@example.test".into())).unwrap();
    }
    assert_eq!(
        run(&mut repo, Command::Begin("buyer@example.test".into())),
        Err(Error::RateLimited)
    );
    let id = latest(&repo, "emailProof");
    let other = Actor::Standard {
        user: "other",
        subject: "other",
    };
    assert_eq!(
        execute(
            &mut repo,
            &Config::default(),
            other,
            Command::Verify {
                id: id.clone(),
                token: "x".repeat(43)
            },
            clock,
            |_| unreachable!()
        ),
        Err(Error::InvalidCredentials)
    );
    assert!(repo.data["records"]["emailProof"][id]["consumedAt"].is_null());
}
