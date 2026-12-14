use super::*;
use member::session::{
    recovery::Actor,
    subscription::{Action, Outcome::*, cancel},
};

#[test]
fn reconcile_without_reposting_after_lost_response() {
    for interval in ["month", "year"] {
        compare(interval);
    }
}

fn compare(interval: &str) {
    let dir = std::env::temp_dir().join(format!(
        "cancel-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/subscription.mjs")
        .arg(interval)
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
    let at = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let run = |user: &str, status, post: Option<member::session::subscription::Outcome>| {
        let mut db = Connection::open(&file).unwrap();
        let mut repo = Store {
            db: &mut db,
            deployment: "tenant",
            cipher: Cipher::new(&"x".repeat(32)).unwrap(),
        };
        cancel(
            &mut repo,
            &Config::default(),
            &Actor::Standard {
                user,
                subject: user,
            },
            "order",
            || at,
            |_, action| match action {
                Action::Observe => status,
                Action::Cancel => post.expect("unexpected provider call"),
            },
        )
        .unwrap()
    };
    assert_eq!(run("other", Active, None), Err((404, "checkout_not_found")));
    assert_eq!(
        run("member", Mismatch, None),
        Err((400, "subscription_identity_mismatch"))
    );
    assert_eq!(
        run("member", Active, Some(Rejected)),
        Err((400, "provider_rejected"))
    );
    assert_eq!(
        run("member", Active, Some(Unknown)),
        Err((503, "provider_outcome_unknown"))
    );
    assert_eq!(
        run("member", Active, None),
        Err((503, "provider_outcome_unknown"))
    );
    for _ in 0..2 {
        assert_eq!(run("member", Terminal, None).unwrap(), expected["reply"]);
    }
    let mut db = Connection::open(&file).unwrap();
    atomic(&mut db, "tenant", |tx| {
        assert_eq!(tx.get("checkout", "order")?.unwrap(), expected["order"]);
        let audits = tx.list("audit")?;
        assert_eq!(audits.len(), 4);
        let mut confirmation = audits
            .into_iter()
            .find(|r| r["action"] == "subscription.cancel")
            .unwrap();
        confirmation.as_object_mut().unwrap().remove("id");
        assert_eq!(confirmation, expected["audit"]);
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
