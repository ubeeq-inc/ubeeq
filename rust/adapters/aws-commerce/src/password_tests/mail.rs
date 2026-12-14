use super::*;
use ubeeq_commerce::mail::{Outcome, run_next};

fn fixture(kind: &str) -> Repo {
    let (mut repo, _) = email_fixture();
    let customer = checksum(&json!(["customer", "reader"]).to_string());
    let (record, owner, job_owner) = match kind {
        "verify_email" => ("emailProof", "reader", customer.as_str()),
        "claim_email" => ("claim", "seller", "seller"),
        _ => ("login", "customer-auth", "customer-auth"),
    };
    let mut proof = repo.data["records"]["login"]["login"].clone();
    proof["ownerId"] = json!(owner);
    proof["customerId"] = json!(customer);
    proof["tokenHash"] = json!(checksum(&"x".repeat(43)));
    repo.data["records"] = json!({"job":{"j":{
        "id":"j","ownerId":job_owner,"deploymentId":"tenant","environment":"live",
        "kind":kind,"state":"pending","attempts":0,"referenceId":"login",
        "dueAt":"2025-01-01T00:00:00Z"
    }}});
    repo.data["records"][record]["login"] = proof;
    repo
}
const BASE: &str = "https://shop.example.test";

#[test]
fn routes_proofs_and_never_persists_links() {
    for (kind, purpose, path) in [
        ("login_email", "login", "sign-in"),
        ("verify_email", "email", "verify-email"),
        ("claim_email", "claim", "claim"),
    ] {
        let mut repo = fixture(kind);
        let id = run_next(
            &mut repo,
            "worker",
            BASE,
            clock,
            |data| {
                assert_eq!(
                    data,
                    json!(["tenant", purpose, "login"]).to_string().as_bytes()
                );
                "x".repeat(43)
            },
            |message| {
                assert_eq!(
                    message["text"],
                    format!("{BASE}/commerce/{path}?id=login&token={}", "x".repeat(43))
                );
                assert_eq!(message["to"], "reader@example.test");
                assert_eq!(message["idempotencyKey"], "j");
                Outcome::Accepted
            },
        )
        .unwrap();
        assert_eq!(id.as_deref(), Some("j"));
        assert_eq!(repo.data["records"]["job"]["j"]["state"], "done");
        assert!(!repo.data.to_string().contains(&"x".repeat(43)));
        assert!(
            run_next(
                &mut repo,
                "other",
                BASE,
                clock,
                |_| unreachable!(),
                |_| unreachable!()
            )
            .unwrap()
            .is_none()
        );
    }
}

#[test]
fn lost_ack_retries_only_when_due_with_same_relay_key() {
    let mut repo = fixture("login_email");
    let mut sent = vec![];
    for (seconds, result) in [
        (0, Outcome::Unknown),
        (1, Outcome::Accepted),
        (2, Outcome::Accepted),
    ] {
        let tick = run_next(
            &mut repo,
            "worker",
            BASE,
            || clock() + time::Duration::seconds(seconds),
            |_| "x".repeat(43),
            |m| {
                sent.push(m);
                result
            },
        )
        .unwrap();
        assert_eq!(tick.is_some(), seconds != 1);
        if seconds < 2 {
            assert_eq!(
                repo.data["records"]["job"]["j"]["lastError"],
                "mail_delivery_unknown"
            );
        }
    }
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
    assert_eq!(repo.data["records"]["job"]["j"]["attempts"], 2);
}

#[test]
fn suppresses_consumed_expired_mismatched_and_unrelated_work() {
    for case in [
        "consumed", "expired", "other", "foreign", "signer", "leased", "missing",
    ] {
        let mut repo = fixture("login_email");
        let rows = &mut repo.data["records"];
        match case {
            "consumed" => rows["login"]["login"]["consumedAt"] = json!("2025-01-01T00:00:00Z"),
            "expired" => rows["login"]["login"]["expiresAt"] = json!("2025-01-01T00:00:00Z"),
            "other" => rows["job"]["j"]["kind"] = json!("package"),
            "foreign" => rows["job"]["j"]["ownerId"] = json!("other"),
            "leased" => {
                rows["job"]["j"]["state"] = json!("running");
                rows["job"]["j"]["leaseUntil"] = json!("2025-01-01T00:05:00Z")
            }
            "missing" => rows["login"] = json!({}),
            _ => {}
        }
        let result = run_next(
            &mut repo,
            "worker",
            BASE,
            clock,
            |_| "y".repeat(43),
            |_| panic!("unexpected relay"),
        );
        match case {
            "foreign" => assert_eq!(result, Err(Error::ForeignScope)),
            "signer" => assert_eq!(result, Err(Error::InvalidCredentials)),
            "leased" | "other" => assert_eq!(result, Ok(None)),
            _ => assert_eq!(repo.data["records"]["job"]["j"]["state"], "done"),
        }
    }
}

#[test]
fn expired_lease_can_be_reclaimed_but_old_completion_is_fenced() {
    struct Race(Repo, usize);
    impl Repository for Race {
        type Tx<'a> = Records<'a>;
        fn transaction<T>(&mut self, f: impl FnOnce(&Records<'_>) -> Result<T>) -> Result<T> {
            self.1 += 1;
            if self.1 == 3 {
                let row = &mut self.0.data["records"]["job"]["j"];
                row["leaseId"] = json!("replacement");
                row["attempts"] = json!(3);
            }
            self.0.transaction(f)
        }
    }
    let mut repo = Race(fixture("login_email"), 0);
    let row = &mut repo.0.data["records"]["job"]["j"];
    row["state"] = json!("running");
    row["leaseUntil"] = json!("2025-01-01T00:00:00Z");
    row["attempts"] = json!(1);
    assert_eq!(
        run_next(
            &mut repo,
            "worker",
            BASE,
            clock,
            |_| "x".repeat(43),
            |_| Outcome::Accepted
        ),
        Err(Error::StaleRevision)
    );
    assert_eq!(repo.0.data["records"]["job"]["j"]["leaseId"], "replacement");
    assert_eq!(repo.0.data["records"]["job"]["j"]["state"], "running");
}
