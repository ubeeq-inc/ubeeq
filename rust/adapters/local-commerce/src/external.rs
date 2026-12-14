use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
use serde_json::json;
use ubeeq_commerce::webhook::claim;
fn normalize(mut data: Value) -> Value {
    let claims = data["claim"].as_array().unwrap().clone();
    for (kind, list) in data.as_object_mut().unwrap() {
        let rows = list.as_array_mut().unwrap();
        for row in rows.iter_mut() {
            if kind == "job" {
                let proof = claims
                    .iter()
                    .find(|p| p["id"] == row["referenceId"])
                    .unwrap();
                row["referenceId"] = proof["purchaseId"].clone();
            }
            if matches!(kind.as_str(), "audit" | "job" | "claim") {
                row.as_object_mut().unwrap().remove("id");
            }
            if kind == "claim" {
                row.as_object_mut().unwrap().remove("tokenHash");
            }
            row.sort_all_objects();
        }
        rows.sort_by_key(Value::to_string);
    }
    data.sort_all_objects();
    data
}
#[test]
fn external_settlement_and_claims_match_node() {
    let dir = std::env::temp_dir().join(format!(
        "external-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/external.mjs")
        .arg(dir.join("node.sqlite"))
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cases: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cases.len(), 11);
    let now = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let key = "x".repeat(32);
    let signer = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    let sign = |data: &[u8]| URL_SAFE_NO_PAD.encode(hmac::sign(&signer, data).as_ref());
    let mut db = Connection::open(&file).unwrap();
    for (step, case) in cases.iter().enumerate() {
        let work = encrypted_transaction(&mut db, "tenant", &key, |tx| claim(tx, "events", now))
            .unwrap()
            .unwrap();
        let rows = std::slice::from_ref(&case["evidence"]);
        if step == 0 {
            // A foreign mapping must roll back before any evidence or access is committed.
            assert_eq!(
                encrypted_transaction(&mut db, "tenant", &key, |tx| {
                    let mut mapping = tx.list("externalMapping")?.pop().unwrap();
                    mapping["merchantId"] = json!("other");
                    tx.update("externalMapping", &mapping)?;
                    work.complete_with_claims(tx, rows, now, sign)
                }),
                Err(Error::ForeignScope)
            );
            assert_eq!(
                encrypted_transaction(&mut db, "tenant", &key, |tx| {
                    let mut offer = tx.get("offer", "book")?.unwrap();
                    offer["connectionId"] = json!("other");
                    tx.update("offer", &offer)?;
                    work.complete_with_claims(tx, rows, now, sign)
                }),
                Err(Error::ForeignScope)
            );

            assert_eq!(
                encrypted_transaction(&mut db, "tenant", &key, |tx| work.complete(tx, rows, now)),
                Err(Error::WorkUnavailable)
            );
            assert_eq!(
                encrypted_transaction(&mut db, "tenant", &key, |tx| work.complete_with_claims(
                    tx,
                    rows,
                    now,
                    |_| String::new()
                )),
                Err(Error::AccountUnavailable)
            );
            encrypted_transaction(&mut db, "tenant", &key, |tx| {
                for k in ["payment", "purchase", "entitlement", "claim", "audit"] {
                    assert!(tx.list(k)?.is_empty());
                }
                Ok(())
            })
            .unwrap();
        }
        let got = encrypted_transaction(&mut db, "tenant", &key, |tx| {
            work.complete_with_claims(tx, rows, now, sign)?;
            assert!(tx.list("checkout")?.is_empty());
            let mut data = json!({});
            for k in [
                "payment",
                "purchase",
                "entitlement",
                "refund",
                "claim",
                "audit",
                "job",
            ] {
                data[k] = json!(
                    tx.list(k)?
                        .into_iter()
                        .filter(|row| k != "job" || row["kind"] == "claim_email")
                        .collect::<Vec<_>>()
                );
            }
            Ok(data)
        })
        .unwrap();
        assert_eq!(
            normalize(got),
            normalize(case["records"].clone()),
            "step {step}"
        );
    }
    drop(db);
    assert!(
        std::process::Command::new("node")
            .arg("tests/external.mjs")
            .arg("--redeem")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let mut db = Connection::open(&file).unwrap();
    let raw = r#"{"id":"after-claim","event_type":"PAYMENT.CAPTURE.REVERSED","resource":{"id":"legacy"}}"#;
    let mut evidence = cases[2]["evidence"].clone();
    evidence["status"] = json!("reversed");
    encrypted_transaction(&mut db, "tenant", &key, |tx| {
        let app = tx.payment_connection("app")?;
        ubeeq_commerce::webhook::accept_verified(tx, &app, raw, now)?;
        let leased = claim(tx, "events", now)?.unwrap();
        leased.complete_with_claims(tx, &[evidence], now, sign)?;
        let grants = tx.list("entitlement")?;
        assert_eq!(grants.len(), 2);
        assert!(grants.iter().all(|g| g["state"] == "revoked"));
        assert_eq!(
            grants
                .iter()
                .filter(|g| g["customerId"].is_string())
                .count(),
            1
        );
        assert_eq!(tx.list("claim")?.len(), 2);
        Ok(())
    })
    .unwrap();
    use ubeeq_commerce::{
        mapping::{Actor, Rejection, Validation},
        reconciliation,
    };
    let actor = || Actor {
        subject: "manager",
        owner: "writer",
        deployment: "tenant",
    };
    let mut proof = cases[3]["evidence"].clone();
    proof["unsupported"] = json!(false);
    let (id, validation) = encrypted_transaction(&mut db, "tenant", &key, |tx| {
        let mut offer = tx.get("offer", "book")?.unwrap();
        offer["id"] = json!("new");
        offer["offerId"] = json!("new");
        offer["published"] = json!(true);
        offer["external"] = json!({"mappingId":"unknown"});
        tx.insert("offer", &offer, None)?;
        let payment = tx
            .list("payment")?
            .into_iter()
            .find(|p| p["providerPaymentId"] == "missing")
            .unwrap();
        let id = payment["id"].as_str().unwrap();
        assert!(matches!(
            Validation::prepare(tx, actor(), "new", id, |_| false)?,
            Err(Rejection::Denied)
        ));
        let check = Validation::prepare(tx, actor(), "new", id, |_| true)?.unwrap();
        assert_eq!(
            check.commit(tx, &proof, now, |_| false)?,
            Some(Rejection::Denied)
        );
        let mut bad = proof.clone();
        bad["paidMinor"] = json!(1199);
        assert_eq!(
            check.commit(tx, &bad, now, |_| true)?,
            Some(Rejection::Unproven)
        );
        assert_eq!(tx.list("externalMapping")?.len(), 1);
        Ok((id.to_owned(), check))
    })
    .unwrap();
    assert_eq!(
        encrypted_transaction(&mut db, "tenant", &key, |tx| {
            let mut offer = tx.get("offer", "new")?.unwrap();
            offer["published"] = json!(false);
            tx.update("offer", &offer)?;
            validation.commit(tx, &proof, now, |_| true)
        }),
        Err(Error::StaleRevision)
    );
    let work = encrypted_transaction(&mut db, "tenant", &key, |tx| {
        assert_eq!(validation.commit(tx, &proof, now, |_| true)?, None);
        let repeat = Validation::prepare(tx, actor(), "new", &id, |_| true)?.unwrap();
        assert_eq!(repeat.commit(tx, &proof, now, |_| true)?, None);
        assert_eq!(tx.list("externalMapping")?.len(), 2);
        assert_eq!(
            tx.list("audit")?
                .iter()
                .filter(|a| a["action"] == "external_mapping.validate")
                .count(),
            1
        );
        assert_eq!(
            tx.list("job")?
                .iter()
                .filter(|j| j["kind"] == "reconcile")
                .count(),
            1
        );
        Ok(reconciliation::claim(tx, "worker", now)?.unwrap())
    })
    .unwrap();
    assert_eq!(
        encrypted_transaction(&mut db, "tenant", &key, |tx| {
            let mut other = proof.clone();
            other["merchantId"] = json!("other");
            work.complete(tx, &[other], None, now, sign)
        }),
        Err(Error::ForeignScope)
    );
    encrypted_transaction(&mut db, "tenant", &key, |tx| {
        work.complete(tx, &[proof], None, now, sign)?;
        let payment = tx.get("payment", &id)?.unwrap();
        assert_eq!(payment["state"], "completed");
        assert_eq!(payment["offerVersionId"], "new");
        assert_eq!(tx.list("claim")?.len(), 3);
        assert!(reconciliation::schedule(tx, now, 100, 30)? > 0);
        assert_eq!(reconciliation::schedule(tx, now, 100, 30)?, 0);
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
