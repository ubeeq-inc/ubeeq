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

#[test]
fn asset_parity() {
    let dir = std::env::temp_dir().join(format!(
        "assets-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let run = |name: &str, extra: Vec<&str>| {
        let out = std::process::Command::new("node")
            .arg("tests/assets.mjs")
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
    for (i, flag) in [false, true].into_iter().enumerate() {
        repo.transaction(|tx| {
            assert_eq!(
                m.availability(tx, "foreign", flag, now)?.unwrap_err().0,
                404
            );
            m.availability(tx, "file", flag, now)?.unwrap();
            for (j, kind) in ["package", "asset"].iter().enumerate() {
                let mut states = json!({});
                for row in tx.list(kind)?.iter().filter(|r| r["ownerId"] == "writer") {
                    states[row["id"].as_str().unwrap()] = row["state"].clone();
                }
                assert_eq!(states, expected[i][j]);
            }
            Ok(())
        })
        .unwrap();
    }
    let mut body = json!({"base64":"iVBORw0KGgo=","label":"image.png","environment":"sandbox","requestId":"upload-01"});
    let upload = m.upload(&body).unwrap();
    assert_eq!(upload.object()["contentType"], "image/png");
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &upload, 10, now))
            .unwrap()
            .unwrap_err()
            .1,
        "creator_storage_limit"
    );
    let pending = repo
        .transaction(|tx| m.reserve_upload(tx, &upload, 11, now))
        .unwrap()
        .unwrap();
    let id = pending["id"].as_str().unwrap();
    assert_eq!(pending["state"], "preparing");
    assert_eq!(
        repo.transaction(|tx| m.availability(tx, id, true, now))
            .unwrap()
            .unwrap_err()
            .1,
        "asset_upload_pending"
    );
    body["publicPreview"] = json!(true);
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &m.upload(&body).unwrap(), 99, now))
            .unwrap()
            .unwrap_err()
            .1,
        "idempotency_conflict"
    );
    body["environment"] = json!("live");
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &m.upload(&body).unwrap(), 99, now))
            .unwrap()
            .unwrap_err()
            .1,
        "public_preview_requires_separate_derivative"
    );
    body["base64"] = json!("YWJj");
    assert_eq!(
        m.upload(&body).err().unwrap().1,
        "public_preview_image_required"
    );
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &upload, 11, now))
            .unwrap()
            .unwrap(),
        pending
    );
    for version in ["", "null", " v1", "v1\n2"] {
        assert!(
            repo.transaction(|tx| m.confirm_upload_version(tx, &upload, version, now))
                .is_err()
        );
    }
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &upload, 11, now))
            .unwrap()
            .unwrap(),
        pending
    );
    let saved = repo
        .transaction(|tx| m.confirm_upload_version(tx, &upload, "v1+/=", now))
        .unwrap();
    assert_eq!(saved["state"], "available");
    assert!(saved.get("uploadPending").is_none());
    let mut expected = upload.object().clone();
    expected["versionId"] = json!("v1+/=");
    assert_eq!(saved["objectId"], expected.to_string());
    assert!(
        repo.transaction(|tx| m.confirm_upload_version(tx, &upload, "v2", now))
            .is_err()
    );
    assert!(
        repo.transaction(|tx| m.confirm_upload(tx, &upload, now))
            .is_err()
    );
    assert_eq!(
        repo.transaction(|tx| m.reserve_upload(tx, &upload, 11, now))
            .unwrap()
            .unwrap(),
        saved
    );
    assert_eq!(
        repo.transaction(|tx| m.confirm_upload_version(tx, &upload, "v1+/=", now))
            .unwrap(),
        saved
    );
    repo.transaction(|tx| {
        m.availability(tx, id, false, now)?.unwrap();
        assert_eq!(
            m.reserve_upload(tx, &upload, 11, now)?.unwrap()["state"],
            "unavailable"
        );
        for action in ["asset.reserve", "asset.register"] {
            assert_eq!(
                tx.list("audit")?
                    .iter()
                    .filter(|r| r["action"] == action)
                    .count(),
                1
            );
        }
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn support_parity() {
    let dir = std::env::temp_dir().join(format!(
        "support-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let run = |name: &str, extra: Vec<&str>| {
        let out = std::process::Command::new("node")
            .arg("tests/support.mjs")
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
    use ubeeq_commerce::{
        mail::{Outcome, run_next},
        management::support::Retry,
    };
    let now = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let input = &expected["input"];
    let checked = repo
        .transaction(|tx| tx.get("offer", "v"))
        .unwrap()
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            repo.transaction(|tx| m.create_gift(tx, "gallery", input, &checked, now))
                .unwrap()
                .unwrap(),
            expected["gift"]
        );
    }
    let id = expected["gift"]["id"].as_str().unwrap();
    repo.transaction(|tx|{
 assert_eq!(tx.list("job")?,vec![expected["job"].clone()]);
 assert_eq!(tx.list("audit")?.len(),1);
 assert_eq!(m.create_gift(tx,"other",input,&checked,now)?.unwrap_err().0,404);
 let mut bad=input.clone();bad["months"]=json!(121);
 assert_eq!(m.create_gift(tx,"gallery",&bad,&checked,now)?.unwrap_err().1,"invalid_gift_duration");
 bad["months"]=json!(4);
 assert_eq!(m.create_gift(tx,"gallery",&bad,&checked,now)?.unwrap_err().0,409);
 assert_eq!(m.revoke_gift(tx,"other",id,now)?.unwrap_err().0,404);
 tx.insert("entitlement",&json!({"id":"g","deploymentId":"tenant","ownerId":"writer","environment":"sandbox","giftId":id,"state":"active"}),None)?;
 m.revoke_gift(tx,"gallery",id,now)?.unwrap();
 assert_eq!(tx.get("entitlement","g")?.unwrap()["state"],"revoked");
 Ok(())}).unwrap();
    assert!(
        run_next(
            &mut repo,
            "worker",
            "https://shop.example.test",
            || now,
            |_| panic!(),
            |_| panic!("revoked gift sent")
        )
        .unwrap()
        .is_some()
    );
    let mut second = input.clone();
    second["requestId"] = json!("gift-next");
    repo.transaction(|tx| m.create_gift(tx, "gallery", &second, &checked, now))
        .unwrap()
        .unwrap();
    run_next(
        &mut repo,
        "worker",
        "https://shop.example.test",
        || now,
        |_| panic!(),
        |msg| {
            assert_eq!(msg["to"], "buyer@example.test");
            assert!(
                msg["text"]
                    .as_str()
                    .unwrap()
                    .ends_with("3 months of subscription access.")
            );
            Outcome::Accepted
        },
    )
    .unwrap()
    .unwrap();
    for i in 0..4 {
        let result = repo
            .transaction(|tx| m.retry(tx, Retry::Resend, "p", now, &|_| "a".repeat(43)))
            .unwrap();
        if i < 3 {
            result.unwrap();
        } else {
            assert_eq!(result.unwrap_err().0, 429);
        }
    }
    repo.transaction(|tx|{
 assert_eq!(tx.list("claim")?.iter().filter(|c|c["consumedAt"].is_null()).count(),1);
 let input=json!({"customerId":"customer","reason":"support","environment":"sandbox","benefit":{"type":"gallery","resourceId":"gallery"}});
 let grant=m.manual_grant(tx,&input,now)?.unwrap()["grant"].clone();
 assert_eq!(grant["assetIds"],json!(["f"]));
 m.revoke_grant(tx,grant["id"].as_str().unwrap(),"cancel",now)?.unwrap();
 assert_eq!(tx.get("entitlement",grant["id"].as_str().unwrap())?.unwrap()["state"],"revoked");
 Ok(())}).unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
