use super::*;
use ubeeq_commerce::{
    management::{Manager, Rejection},
    mapping::Actor,
};
#[test]
fn management_parity() {
    let dir = std::env::temp_dir().join(format!(
        "offers-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let run = |name: &str, extra: Vec<&str>| {
        let out = std::process::Command::new("node")
            .arg("tests/management.mjs")
            .arg(dir.join(name))
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let expected: Value = serde_json::from_slice(&run("node.sqlite", vec!["execute"])).unwrap();
    run("test.sqlite", vec![]);
    let mut db = Connection::open(&file).unwrap();
    let mut repo = Store {
        db: &mut db,
        deployment: "tenant",
        cipher: Cipher::new(&"x".repeat(32)).unwrap(),
    };
    let actor = || Actor {
        subject: "admin",
        owner: "writer",
        deployment: "tenant",
    };
    assert!(Manager::authorize(actor(), |_| false).is_err());
    let m = Manager::authorize(actor(), |_| true).unwrap();
    let now = OffsetDateTime::now_utc();
    repo.transaction(|tx| {
        assert_eq!(
            m.visibility(tx, "foreign", false, None, now)?,
            Some(Rejection::Missing)
        );
        assert_eq!(
            m.visibility(tx, "v2", false, Some("wrong"), now)?,
            Some(Rejection::Missing)
        );
        assert_eq!(
            m.visibility(tx, "v2", true, None, now)?,
            Some(Rejection::Superseded)
        );
        assert_eq!(m.visibility(tx, "v2", false, Some("books"), now)?, None);
        assert_eq!(m.visibility(tx, "v3", true, None, now)?, None);
        Ok(())
    })
    .unwrap();
    repo.transaction(|tx|{
 let mut actual=m.history(tx)?;
 for audit in actual["audits"].as_array_mut().unwrap(){audit.as_object_mut().unwrap().retain(|k,_|matches!(k.as_str(),"actorId"|"resourceId"|"action"));}
 for (key,field) in [("offers","id"),("audits","resourceId")]{actual[key].as_array_mut().unwrap().sort_by_key(|v|v[field].to_string());}
 assert_eq!(actual,expected);
 let h=m.with_connections(tx,&json!({"a":{"id":"a","deploymentId":"tenant","ownerId":"writer","clientId":"secret1234","retiredCredentialReferences":["private"]},"b":{"ownerId":"other"}}),&json!([{"connectionId":"a","action":"setup"},{"connectionId":"b","action":"foreign"}]))?;
 assert_eq!(h["connectionAudits"],json!([{"action":"setup"}]));
 assert_eq!(h["connections"],json!([{"id":"a","deploymentId":"tenant","ownerId":"writer","maskedClientId":"••••1234","credentialCleanupPending":true}]));
 Ok(())}).unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn publication_parity() {
    let dir = std::env::temp_dir().join(format!(
        "publication-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let run = |name: &str, extra: Vec<&str>| {
        let out = std::process::Command::new("node")
            .arg("tests/publication.mjs")
            .arg(dir.join(name))
            .args(extra)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let expected: Value = serde_json::from_slice(&run("node.sqlite", vec!["execute"])).unwrap();
    run("test.sqlite", vec![]);
    let mut db = Connection::open(&file).unwrap();
    let mut repo = Store {
        db: &mut db,
        deployment: "tenant",
        cipher: Cipher::new(&"x".repeat(32)).unwrap(),
    };
    let m = Manager::authorize(
        Actor {
            subject: "admin",
            owner: "writer",
            deployment: "tenant",
        },
        |_| true,
    )
    .unwrap();
    let apps = json!({"app":expected["app"]});
    let cmd = &expected["command"];
    let now = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    for _ in 0..2 {
        let created = repo
            .transaction(|tx| m.publish(tx, &apps, cmd, now))
            .unwrap()
            .unwrap();
        assert_eq!(created, expected["published"]);
    }
    repo.transaction(|tx| {
        for (kind, want) in expected["snapshot"].as_object().unwrap() {
            let mut rows = tx.list(kind)?;
            rows.sort_by_key(|r| r["id"].as_str().unwrap().to_owned());
            let mut want = want.clone();
            want.as_array_mut()
                .unwrap()
                .sort_by_key(|r| r["id"].as_str().unwrap().to_owned());
            assert_eq!(json!(rows), want, "{kind}");
        }
        for (field, value, code) in [
            ("amountMinor", json!(401), "idempotency_conflict"),
            (
                "external",
                json!({"url":"https://paypal.me/seller","mappingId":"m","validatedAt":"forged"}),
                "invalid_external_link",
            ),
            ("currency", json!("BAD"), "unsupported_currency"),
            ("previews", json!(["file"]), "invalid_offer_asset"),
            ("files", json!(["preview"]), "invalid_offer_asset"),
            (
                "benefits",
                json!([{"type":"download","resourceId":"missing"}]),
                "download_not_in_snapshot",
            ),
            (
                "benefits",
                json!([{"type":"discord_role","resourceId":"a","guildId":"b","roleId":"c"}]),
                "discord_role_not_configured",
            ),
        ] {
            let mut bad = cmd.clone();
            if field != "amountMinor" {
                bad["requestId"] = json!("publish-2");
            }
            bad[field] = value;
            assert_eq!(m.publish(tx, &apps, &bad, now)?.unwrap_err().1, code);
        }
        let mut create = cmd.clone();
        create.as_object_mut().unwrap().shift_remove("offerId");
        create["requestId"] = json!("new-offer");
        assert_eq!(
            m.publish(tx, &apps, &create, now)?.unwrap_err().1,
            "offer_slug_conflict"
        );
        assert_eq!(tx.list("audit")?.len(), 1);
        create["slug"] = json!("new-book");
        let new = m.publish(tx, &apps, &create, now)?.unwrap();
        assert_eq!(new["version"], 1);
        assert_ne!(new["offerId"], "book");
        assert_eq!(m.publish(tx, &apps, &create, now)?.unwrap(), new);
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
