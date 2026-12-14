use super::*;
use ubeeq_commerce::storefront::{Visibility::*, discover, preview};
#[test]
fn storefront_contract_and_public_boundaries() {
    let dir = std::env::temp_dir().join(format!(
        "storefront-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("test.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/storefront.mjs")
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
    repo.transaction(|tx| {
        let mut offer = tx.get("offer", "e")?.unwrap();
        offer["credentialReference"] = json!("secret-reference");
        offer["benefits"][0]["private"] = json!("secret-benefit");
        offer["external"]["private"] = json!("secret-external");
        tx.update("offer", &offer)?;
        assert!(preview(tx, "sample")?.is_some());
        for id in ["removed", "file", "missing"] {
            assert!(preview(tx, id)?.is_none())
        }
        Ok(())
    })
    .unwrap();
    let rows = discover(&mut repo, "writer", "sandbox", |o| {
        Ok(if o["id"] == "held" { Hide } else { Show(None) })
    })
    .unwrap();
    assert_eq!(json!(rows), expected);
    assert!(!expected.to_string().contains("secret-"));
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["amountMinor"], 550);
    assert_eq!(rows[0]["external"]["automatic"], true);
    assert_eq!(rows[1]["availableForCheckout"], false);
    assert_eq!(rows[2]["external"]["automatic"], false);
    let mut second = Connection::open(&file).unwrap();
    let rows = discover(&mut repo, "writer", "sandbox", |o| {
        if o["id"] != "e" {
            return Ok(Hide);
        }
        encrypted_transaction(&mut second, "tenant", &"x".repeat(32), |tx| {
            let mut changed = o.clone();
            changed["published"] = json!(false);
            tx.update("offer", &changed)
        })?;
        Ok(Show(None))
    })
    .unwrap();
    assert!(rows.is_empty());
    drop(second);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
