use super::*;
use serde_json::json;
use time::Duration;
use ubeeq_commerce::webhook::{accept_verified, claim};

fn normalized(mut snapshot: Value) -> Value {
    for rows in snapshot.as_object_mut().unwrap().values_mut() {
        let rows = rows.as_array_mut().unwrap();
        rows.sort_by_key(|row| row["id"].to_string());
        for row in rows {
            row.as_object_mut().unwrap().remove("leaseId");
            row.sort_all_objects();
        }
    }
    snapshot.sort_all_objects();
    snapshot
}

#[test]
fn event_jobs_match_node_and_reject_stale_workers() {
    let dir = std::env::temp_dir().join(format!(
        "event-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/events.mjs")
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
    assert_eq!(cases.len(), 4);
    let now = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let mut db = Connection::open(&file).unwrap();
    for expected in cases {
        let work = encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
            claim(tx, "worker", now)
        })
        .unwrap()
        .unwrap();
        assert!(work.request(now).unwrap().is_none());
        let got = encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
            work.complete(tx, &[], now)?;
            let mut snapshot = json!({});
            for k in ["event", "checkout", "job", "payment", "entitlement"] {
                snapshot[k] = json!(tx.list(k)?);
            }
            Ok(snapshot)
        })
        .unwrap();
        assert_eq!(normalized(got), normalized(expected));
        assert_eq!(
            encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| work.complete(
                tx,
                &[],
                now
            )),
            Err(Error::StaleRevision)
        );
    }
    let app = json!({"deploymentId":"tenant","environment":"sandbox","ownerId":"creator","id":"app","webhookId":"WH","state":"connected"});
    let key = "x".repeat(32);
    encrypted_transaction(&mut db,"tenant",&key,|tx|{
        let mut order=tx.get("checkout","approved")?.unwrap();
        let offer=json!({"deploymentId":"tenant","environment":"sandbox","ownerId":"creator","id":"v1","offerId":"book","version":1,"connectionId":"app","merchantId":"seller","files":["file"],"benefits":[{"type":"download","resourceId":"file"}]});
        tx.insert("offer",&offer,None)?;
        tx.insert("customer",&json!({"deploymentId":"tenant","environment":"live","ownerId":"buyer","id":"buyer"}),None)?;
        order.as_object_mut().unwrap().extend(json!({"offerVersionId":"v1","customerId":"buyer","reference":"ref","merchantId":"seller","currency":"USD","amountMinor":1200}).as_object().unwrap().clone());
        tx.update("checkout",&order)
    }).unwrap();
    for (name, status, grant) in [
        ("COMPLETED", "completed", "active"),
        ("REVERSED", "reversed", "revoked"),
    ] {
        let raw =
            json!({"id":name,"event_type":format!("PAYMENT.CAPTURE.{name}"),"resource":{"id":"C"}})
                .to_string();
        let work = encrypted_transaction(&mut db, "tenant", &key, |tx| {
            accept_verified(tx, &app, &raw, now)?;
            claim(tx, "worker", now)
        })
        .unwrap()
        .unwrap();
        let evidence = json!({"orderId":"order-approved","captureId":"C","reference":"ref","merchantId":"seller","currency":"USD","paidMinor":1200,"refundedMinor":0,"updatedAt":"2024-01-31T12:34:56.789Z","status":status});
        encrypted_transaction(&mut db, "tenant", &key, |tx| {
            work.complete(tx, &[evidence], now)?;
            assert_eq!(tx.list("entitlement")?[0]["state"], grant);
            assert_eq!(tx.list("payment")?[0]["notificationEventId"], work.id());
            assert_eq!(tx.get("event", work.id())?.unwrap()["state"], "processed");
            Ok(())
        })
        .unwrap();
    }
    let raw = r#"{"id":"fresh","event_type":"PAYMENT.CAPTURE.COMPLETED","resource":{"id":"C"}}"#;
    encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        accept_verified(tx, &app, raw, now)
    })
    .unwrap();
    let old = encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        claim(tx, "one", now)
    })
    .unwrap()
    .unwrap();
    assert!(old.matches_connection(&app));
    let mut other = app.clone();
    other["ownerId"] = json!("other");
    assert!(!old.matches_connection(&other));
    let later = now + Duration::minutes(5);
    let new = encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        claim(tx, "two", later)
    })
    .unwrap()
    .unwrap();
    assert_eq!(old.id(), new.id());
    assert_eq!(
        encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| old
            .retry(tx, later)),
        Err(Error::StaleRevision)
    );
    assert_eq!(
        encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| new.complete(
            tx,
            &[json!({"captureId":"other","orderId":"order-approved"})],
            later
        )),
        Err(Error::ForeignScope)
    );
    encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        new.retry(tx, later)
    })
    .unwrap();
    let end = now + Duration::days(30);
    let expired = encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        claim(tx, "three", end)
    })
    .unwrap()
    .unwrap();
    assert!(expired.request(end).is_err());
    encrypted_transaction(&mut db, "tenant", &"x".repeat(32), |tx| {
        expired.retry(tx, end)?;
        assert_eq!(
            tx.get("event", expired.id())?.unwrap()["lastError"],
            "event_payload_expired_recheck_required"
        );
        assert_eq!(tx.get("job", expired.id())?.unwrap()["state"], "failed");
        assert_eq!(tx.list("payment")?.len(), 1);
        Ok(())
    })
    .unwrap();
    let encrypted: String = db
        .query_row(
            "SELECT payload FROM commerce_records WHERE kind='event' AND id=?",
            [expired.id()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!encrypted.contains("resource"));
    assert!(encrypted.contains("ciphertext"));
    assert_eq!(
        encrypted_transaction(&mut db, "tenant", &"y".repeat(32), |tx| tx.list("event")),
        Err(Error::Storage)
    );
    drop(db);
    assert!(
        std::process::Command::new("node")
            .arg("tests/events.mjs")
            .arg("--read")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_dir_all(dir).unwrap();
}
