use super::*;
use serde_json::json;
use ubeeq_commerce::member::{
    Config,
    session::{
        checkout::{Operation::*, execute},
        recovery::Actor,
    },
};

#[test]
fn checkout_and_capture_replay_match_service() {
    let dir = std::env::temp_dir().join(format!(
        "checkout-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/checkout.mjs")
        .arg(dir.join("node.sqlite"))
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut db = Connection::open(&file).unwrap();
    let at = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    atomic(&mut db, "tenant", |tx| {
        let run = |user: &str, op| {
            execute(
                tx,
                &Config::default(),
                &Actor::Standard {
                    user,
                    subject: user,
                },
                "order",
                op,
                at,
            )
        };
        assert_eq!(run("other", Status)?, None);
        assert_eq!(run("other", Capture)?, None);
        assert!(tx.list("job")?.is_empty());
        assert_eq!(run("member", Status)?.unwrap(), expected["status"]);
        assert_eq!(run("member", Capture)?.unwrap(), expected["capture"]);
        assert_eq!(tx.list("job")?, vec![expected["job"].clone()]);
        let mut job = expected["job"].clone();
        job["state"] = json!("failed");
        job["attempts"] = json!(3);
        job["lastError"] = json!("timeout");
        job["dueAt"] = json!("2099-01-01T00:00:00.000Z");
        tx.update("job", &job)?;
        for _ in 0..2 {
            run("member", Capture)?;
            assert_eq!(tx.list("job")?, vec![expected["retry"].clone()]);
        }
        for state in ["running", "done"] {
            job["state"] = json!(state);
            tx.update("job", &job)?;
            run("member", Capture)?;
            assert_eq!(tx.list("job")?, vec![job.clone()]);
        }
        let mut grant = tx.get("entitlement", "grant")?.unwrap();
        grant["endsAt"] = grant["startsAt"].clone();
        tx.update("entitlement", &grant)?;
        assert!(
            run("member", Status)?
                .unwrap()
                .get("collectionPurchaseId")
                .is_none()
        );
        job["referenceId"] = json!("elsewhere");
        tx.update("job", &job)?;
        assert_eq!(run("member", Capture), Err(Error::ForeignScope));
        let mut order = tx.get("checkout", "order")?.unwrap();
        order["state"] = json!("completed");
        tx.update("checkout", &order)?;
        assert_eq!(run("member", Capture)?, Some(json!({"state":"completed"})));
        assert_eq!(tx.list("job")?, vec![job]);
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
