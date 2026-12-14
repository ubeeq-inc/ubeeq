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
