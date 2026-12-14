use super::*;
use serde_json::json;
use ubeeq_commerce::settlement::reconcile;

fn canonical(rows: &mut Value) {
    for (kind, list) in rows.as_object_mut().unwrap() {
        let list = list.as_array_mut().unwrap();
        for row in list.iter_mut() {
            if kind == "audit" || (kind == "job" && row["kind"] == "discord") {
                row.as_object_mut().unwrap().remove("id");
            }
            row.sort_all_objects();
        }
        list.sort_by_key(Value::to_string);
    }
}
#[test]
fn checkout_settlement_matches_node_after_each_event() {
    let dir = std::env::temp_dir().join(format!(
        "settlement-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("rust.sqlite");
    let output = std::process::Command::new("node")
        .arg("tests/settlement.mjs")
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
    let at = OffsetDateTime::from_unix_timestamp_nanos(1706704496789000000).unwrap();
    let mut db = Connection::open(&file).unwrap();
    let first = &cases[0]["evidence"];
    let result = atomic(&mut db, "tenant", |tx| {
        let order = tx.get("checkout", "static")?.unwrap();
        let mut completed = first.clone();
        completed["status"] = json!("completed");
        reconcile(tx, &order, &[completed, json!({})], None, at).map(|_| ())
    });
    assert_eq!(result, Err(Error::InvalidRecord));
    atomic(&mut db, "tenant", |tx| {
        for kind in ["payment", "purchase", "audit", "entitlement", "job"] {
            assert!(tx.list(kind)?.is_empty());
        }
        let mut order = tx.get("checkout", "static")?.unwrap();
        order["ownerId"] = json!("other");
        assert_eq!(
            reconcile(tx, &order, &[], None, at).err(),
            Some(Error::StaleRevision)
        );
        Ok(())
    })
    .unwrap();
    for (index, case) in cases.iter().enumerate() {
        let mode = case["mode"].as_str().unwrap();
        atomic(&mut db, "tenant", |tx| {
            let order = tx.get("checkout", mode)?.unwrap();
            let result = reconcile(
                tx,
                &order,
                std::slice::from_ref(&case["evidence"]),
                Some(&format!("event-{mode}")),
                at,
            )?;
            assert_eq!(result.verified, case["verified"], "{mode} {index}");
            assert_eq!(json!(result.payments), case["payments"], "{mode} {index}");
            let mut expected = case["rows"].clone();
            let mut rows = json!({});
            for kind in expected.as_object().unwrap().keys() {
                rows[kind] = json!(tx.list(kind)?);
            }
            canonical(&mut rows);
            canonical(&mut expected);
            for (kind, list) in expected.as_object().unwrap() {
                assert_eq!(rows[kind], *list, "{mode} case {index}, {kind}");
            }
            Ok(())
        })
        .unwrap();
    }
    atomic(&mut db,"tenant",|tx|{
        let order=tx.get("checkout","collection")?.unwrap();
        let mut conflicting=first.clone();
        conflicting["captureId"]=json!("additional");
        conflicting["orderId"]=order["providerOrderId"].clone();
        conflicting["reference"]=order["reference"].clone();
        conflicting["status"]=json!("completed");
        let count=tx.list("purchase")?.len();
        ubeeq_commerce::settlement::settle_capture(tx,&order,&[conflicting],at)?;
        assert_eq!(tx.get("checkout","collection")?.unwrap()["state"],"needs_review");
        assert_eq!(tx.list("purchase")?.len(),count);
        let mut asset=json!({"id":"new","deploymentId":"tenant","ownerId":"writer","environment":"sandbox","label":"🌟","byteLength":42});
        tx.insert("asset",&asset,None)?;
        let offer=tx.get("offer","latest")?.unwrap();
        assert_eq!(ubeeq_commerce::settlement::package_size(tx,&offer)?,22+42+76+2*6);
        asset["byteLength"]=json!(u32::MAX);
        tx.update("asset",&asset)?;
        assert_eq!(ubeeq_commerce::settlement::package_size(tx,&offer),Err(Error::InvalidAsset));
        Ok(())
    }).unwrap();
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
