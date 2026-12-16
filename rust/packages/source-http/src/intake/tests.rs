use super::*;

fn stage<'a>(work: Option<&'a Value>) -> Stage<'a> {
    Stage {
        scope: Scope {
            instance: "instance",
            tenant: "tenant",
            creator: "creator",
            cell: "cell",
            region: "region",
            bucket: "bucket",
        },
        actor: "current",
        permission: Permission::Edit,
        work,
        maximum_bytes: 1234,
        local: false,
    }
}
fn original() -> Value {
    json!({"originalFilename":" demo.png ","sizeBytes":1234,"mimeType":"image/png","checksumSha256":"b".repeat(64)})
}
fn project(v: &Value) -> Result<Value> {
    Ok(v.clone())
}

#[test]
fn authority_and_id_come_from_the_enclosing_transaction() {
    let host = stage(None);
    let mut input = original();
    input["fileId"] = json!("forged");
    input["actorId"] = json!("stranger");
    input["actorRole"] = json!("admin");
    input["storageKey"] = json!("other");
    let p = host.prepare("generated", &input, 1, project).unwrap();
    assert_eq!(p.file["fileId"], "generated");
    assert_eq!(
        p.file["storageKey"],
        host.scope.object_key("generated").unwrap()
    );
    assert_eq!(p.file["originalFilename"], "demo.png");
    assert_eq!(p.file["uploadState"], "pending");
    assert_eq!(p.file["downloadable"], false);
    assert_eq!(p.file["premium"], false);
    assert_eq!(p.file["revision"], 1);
    assert_eq!(p.audit["actorUserId"], "current");
    assert_eq!(p.audit["actorRole"], "creator");
    assert_eq!(p.audit["detail"]["fileId"], p.file["fileId"]);
    assert_eq!(p.audit["createdAt"], p.file["createdAt"]);
    assert_eq!(p.audit["createdAt"], "1970-01-01T00:00:00.001Z");
    assert!(p.file.get("uploadUrl").is_none());
    assert!(p.file.get("actorId").is_none());
    assert!(p.file.get("auditId").is_none());
}

#[test]
fn scoped_work_and_write_access_are_required() {
    let mut input = original();
    input["publishingWorkId"] = json!("work");
    for w in [
        Value::Null,
        json!({"id":"work","creatorId":"other"}),
        json!({"id":"other","creatorId":"creator"}),
        json!({"id":"work","creatorId":"creator","tenantId":"other"}),
        json!({"id":"work","creatorId":"creator","archivedAt":"then"}),
        json!({"id":"work","creatorId":"creator","deletedAt":"then"}),
    ] {
        assert!(stage(Some(&w)).prepare("id", &input, 0, project).is_err());
    }
    let w = json!({"id":"work","creatorId":"creator","tenantId":"tenant"});
    let mut host = stage(Some(&w));
    host.permission = Permission::Admin;
    let p = host.prepare("id", &input, 0, project).unwrap();
    assert_eq!(p.file["metadata"]["publishingWorkId"], "work");
    assert_eq!(p.audit["actorRole"], "admin");
    host.permission = Permission::Read;
    assert!(host.prepare("id", &input, 0, project).is_err());
    host.permission = Permission::Edit;
    input["creatorId"] = json!("other");
    assert!(host.prepare("id", &input, 0, project).is_err());
}

#[test]
fn no_pending_record_on_bad_checksums_limits_or_host_mutation() {
    let host = stage(None);
    for (key, value) in [
        ("checksumSha256", json!("x".repeat(64))),
        ("sizeBytes", json!(1235)),
        ("sizeBytes", json!(-1)),
        ("originalFilename", json!("\n\r")),
        ("mimeType", json!("x/y/z")),
    ] {
        let mut input = original();
        input[key] = value;
        assert!(host.prepare("id", &input, 0, project).is_err());
    }
    assert!(host.prepare("a/b", &original(), 0, project).is_err());
    for (key, value) in [
        ("tenantId", json!("other")),
        ("sizeBytes", json!(1)),
        ("downloadable", json!(true)),
        ("checksumSha256", json!("c".repeat(64))),
        ("cancellation", json!({})),
    ] {
        assert!(
            host.prepare("id", &original(), 0, |v| {
                let mut out = v.clone();
                out[key] = value;
                Ok(out)
            })
            .is_err()
        );
    }
}
