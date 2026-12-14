use super::*;
use ubeeq_commerce::member::session::{
    checkout::submission::{Request::*, execute},
    recovery::Actor,
};
#[test]
fn quotes_submission_and_replay_match_node() {
    let dir = std::env::temp_dir().join(format!(
        "submission-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/submission.mjs")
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
    let mut repo = Store {
        db: &mut db,
        deployment: "tenant",
        cipher: Cipher::new(&"x".repeat(32)).unwrap(),
    };
    let actor = Actor::Standard {
        user: "member",
        subject: "member",
    };
    let config = Config::default();
    let clock = || OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let policy = |_: &Value| Ok(vec!["z".to_owned(), "a".to_owned(), "a".to_owned()]);
    let submit = |amount| Submit {
        token: "checkout-key".into(),
        expected: Some(json!(amount)),
    };
    let run = |repo: &mut Store<'_>, version: &str, request| {
        execute(repo, &config, &actor, version, request, policy, clock).unwrap()
    };
    assert_eq!(
        run(&mut repo, "volume", submit(1003)),
        Err((409, "checkout_price_changed"))
    );
    repo.transaction(|tx| {
        assert_eq!(tx.get("gift", "gift")?.unwrap()["state"], "pending");
        assert!(tx.list("checkout")?.is_empty());
        assert_eq!(tx.list("rate")?, vec![expected["rate"].clone()]);
        Ok(())
    })
    .unwrap();
    assert_eq!(run(&mut repo, "volume", Quote).unwrap(), expected["quote"]);
    for version in ["annual", "external"] {
        let quote = run(&mut repo, version, Quote).unwrap();
        assert_eq!(quote["amountMinor"], 1003);
        assert!(quote.get("ownershipDiscount").is_none());
    }
    let one = execute(
        &mut repo,
        &config,
        &actor,
        "volume",
        Quote,
        |_| Ok(vec!["a".into()]),
        clock,
    )
    .unwrap()
    .unwrap();
    assert_eq!(one["amountMinor"], 802);
    let reply = run(&mut repo, "volume", submit(752)).unwrap();
    assert_eq!(
        execute(
            &mut repo,
            &config,
            &actor,
            "volume",
            submit(1),
            |_| panic!("replayed policy"),
            clock
        )
        .unwrap()
        .unwrap(),
        reply
    );
    assert_eq!(
        run(&mut repo, "annual", submit(752)),
        Err((409, "idempotency_conflict"))
    );
    let mut order = reply["order"].clone();
    for key in ["reference", "captureRequestId"] {
        assert_eq!(order[key].as_str().unwrap().len(), 36);
        order[key] = expected["order"][key].clone();
    }
    assert_eq!(order, expected["order"]);
    repo.transaction(|tx| {
        assert_eq!(tx.list("job")?, vec![expected["job"].clone()]);
        assert_eq!(tx.list("checkout")?.len(), 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM commerce_uniques WHERE kind='checkout'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        2
    );
    drop(db);
    assert!(
        std::process::Command::new("node")
            .env("READ_BACK", "1")
            .arg("tests/submission.mjs")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_dir_all(dir).unwrap();
}
