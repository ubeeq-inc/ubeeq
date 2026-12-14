use super::*;
use serde_json::json;
use std::process::Command;
use ubeeq_commerce::member::{
    Config,
    session::{
        download::{Denied, Links, Selection},
        recovery::Actor,
    },
};

#[test]
fn signed_download_and_gallery_match_the_local_runtime() {
    let file = std::env::temp_dir().join(format!(
        "commerce-links-{}-{}.sqlite",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    let output = Command::new("node")
        .arg("tests/downloads.mjs")
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected: Value = serde_json::from_slice(&output.stdout).unwrap();
    for case in expected["names"].as_array().unwrap() {
        assert_eq!(
            ubeeq_commerce::member::session::download::filename(
                case[0].as_str().unwrap(),
                case[1].as_str().unwrap()
            ),
            case[2]
        );
    }
    let mut db = Connection::open(&file).unwrap();
    let at = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let links = Links::new("https://shop.example.test/", &"x".repeat(32)).unwrap();
    let config = Config::default();
    let member = Actor::Standard {
        user: "member",
        subject: "member",
    };
    let other = Actor::Standard {
        user: "other",
        subject: "other",
    };
    atomic(&mut db, "tenant", |tx| {
        assert_eq!(
            links.authorize(tx, &config, &member, "photo", at)?.unwrap(),
            expected["link"]
        );
        assert_eq!(
            links.authorize(tx, &config, &other, "photo", at)?,
            Err(Denied::Access)
        );
        assert!(matches!(
            links.gallery(tx, &config, &other, Selection::Purchase("sale"), at)?,
            Err(Denied::MissingPurchase)
        ));
        for (selection, key) in [
            (Selection::Purchase("sale"), "sale"),
            (Selection::Gift("gift"), "gift"),
        ] {
            let gallery = links.gallery(tx, &config, &member, selection, at)?.unwrap();
            assert_eq!(
                gallery.render(None)?,
                json!({"html":expected[key],"refreshAfterSeconds":240})
            );
        }
        let token = expected["signed"].as_str().unwrap();
        let proof = links.resolve(tx, "photo", token, at)?.unwrap();
        proof.verify_bytes(b"abc").unwrap();
        assert_eq!(proof.verify_bytes(b"abd"), Err(Denied::Unavailable));
        assert_eq!(proof.verify_bytes(b"ab"), Err(Denied::Unavailable));
        assert!(matches!(
            links.resolve(tx, "zip", token, at)?,
            Err(Denied::Invalid)
        ));
        assert!(matches!(
            links.resolve(tx, "photo", &format!("{token}."), at)?,
            Err(Denied::Invalid)
        ));
        assert!(matches!(
            links.resolve(tx, "photo", token, at + time::Duration::minutes(5))?,
            Err(Denied::Invalid)
        ));
        let wrong = Links::new("https://shop.example.test", &"y".repeat(32)).unwrap();
        assert!(matches!(
            wrong.resolve(tx, "photo", token, at)?,
            Err(Denied::Invalid)
        ));
        let zip = links.authorize(tx, &config, &member, "zip", at)?.unwrap();
        let zip_token = zip["url"]
            .as_str()
            .unwrap()
            .split_once("?token=")
            .unwrap()
            .1;
        assert_eq!(
            links
                .resolve(tx, "zip", zip_token, at)?
                .unwrap()
                .sources
                .len(),
            1
        );
        let mut photo = tx.get("asset", "photo")?.unwrap();
        photo["state"] = json!("preparing");
        tx.update("asset", &photo)?;
        assert!(matches!(
            links.resolve(tx, "zip", zip_token, at)?,
            Err(Denied::Unavailable)
        ));
        assert_eq!(
            links.authorize(tx, &config, &member, "photo", at)?,
            Err(Denied::Preparing)
        );
        photo["state"] = json!("available");
        tx.update("asset", &photo)?;
        tx.db.execute("UPDATE commerce_records SET owner='second',payload=json_set(payload,'$.ownerId','second') WHERE kind='asset' AND id='photo'",[]).unwrap();
        assert!(matches!(links.resolve(tx,"photo",token,at)?,Err(Denied::Access)));
        assert_eq!(links.authorize(tx,&config,&member,"photo",at)?,Err(Denied::Access));
        tx.db.execute("UPDATE commerce_records SET owner='writer',payload=json_set(payload,'$.ownerId','writer') WHERE kind='asset' AND id='photo'",[]).unwrap();
        for mut grant in tx.list("entitlement")? {
            grant["state"] = json!("revoked");
            tx.update("entitlement", &grant)?;
        }
        assert!(matches!(
            links.resolve(tx, "photo", token, at)?,
            Err(Denied::Access)
        ));
        assert!(matches!(
            links.gallery(tx, &config, &member, Selection::Gift("gift"), at)?,
            Err(Denied::Gallery)
        ));
        Ok(())
    })
    .unwrap();
    atomic(&mut db, "foreign", |tx| {
        assert!(matches!(
            links.resolve(tx, "photo", expected["signed"].as_str().unwrap(), at)?,
            Err(Denied::Invalid)
        ));
        Ok(())
    })
    .unwrap();
    drop(db);
    std::fs::remove_file(file).unwrap();
}
