use serde_json::{Value, json};
use ubeeq_collection_release::manifest::{prepare, read};
use ubeeq_runtime_contracts::identity::{canonical_json, fingerprint};

fn request(n: usize) -> Value {
    let mut rows = vec![];
    for i in 0..n {
        rows.push(json!({"resultId":format!("result-{i}"),"publicationId":format!("copy-{i}"),
            "workId":"work","contentRevision":"revision","collectionRevision":"1","placementId":"placement",
            "audience":"everyone","required":true,"kind":"website","deploymentRevision":"v2",
            "target":{"provider":"web","accountId":"user","connectionId":"origin","targetId":"site","postType":"page"}}));
    }
    json!({"tenantId":"tenant","creatorId":"creator","collectionId":"collection","releaseId":"release",
            "generation":3,"requirements":rows})
}
fn unpack(
    q: &Value,
    doc: &Value,
) -> Result<Vec<Value>, ubeeq_collection_release::plans::PlanError> {
    read(
        q,
        &doc["reference"],
        doc["chunks"].as_array().unwrap().clone(),
    )
}
#[test]
fn count_limit_and_unordered_read() {
    for count in [0, 1, 100, 101, 201] {
        let q = request(count);
        let mut output = prepare(&q).unwrap();
        assert_eq!(output["reference"]["chunkCount"], count.div_ceil(100));
        output["chunks"].as_array_mut().unwrap().reverse();
        assert_eq!(
            Value::Array(unpack(&q, &output).unwrap()),
            q["requirements"]
        );
    }
}
#[test]
fn byte_limits_count_utf8_separators_and_variable_index() {
    let mut q = request(12);
    q["maximumChunkResults"] = json!(1);
    for (i, r) in q["requirements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        r["resultId"] = json!(format!("r{i:02}"));
        r["publicationId"] = json!(format!("p{i:02}"));
        r["annotation"] = json!("é".repeat(500));
    }
    let output = prepare(&q).unwrap();
    let size = canonical_json(&output["chunks"][0]).len();
    assert_eq!(canonical_json(&output["chunks"][10]).len(), size + 1);
    q["maximumChunkBytes"] = json!(size);
    assert!(prepare(&q).is_err());
    q["maximumChunkBytes"] = json!(size + 1);
    assert_eq!(prepare(&q).unwrap(), output);
}
#[test]
fn checksum_scope_and_sequence_are_independent() {
    let mut q = request(2);
    q["maximumChunkResults"] = json!(1);
    let doc = prepare(&q).unwrap();
    for field in ["tenantId", "creatorId", "collectionId", "releaseId"] {
        let mut other = q.clone();
        other[field] = json!("different");
        assert!(unpack(&other, &doc).is_err());
    }
    for field in ["generation", "resultCount", "chunkCount", "checksumSha256"] {
        let mut changed = doc.clone();
        changed["reference"][field] = json!(7);
        assert!(unpack(&q, &changed).is_err());
    }
    let mut changed = doc.clone();
    changed["chunks"][0]["requirements"][0]["audience"] = json!("wider");
    assert!(unpack(&q, &changed).is_err());
    let mut repeated = doc.clone();
    repeated["chunks"][1] = doc["chunks"][0].clone();
    assert!(unpack(&q, &repeated).is_err());
}
#[test]
fn duplicate_identities_across_valid_parts_are_rejected() {
    let mut q = request(2);
    q["maximumChunkResults"] = json!(1);
    let mut doc = prepare(&q).unwrap();
    let mut duplicate = doc["chunks"][0]["requirements"][0].clone();
    duplicate["resultId"] = json!("unique");
    let part = &mut doc["chunks"][1];
    part["requirements"][0] = duplicate.clone();
    part.as_object_mut().unwrap().remove("checksumSha256");
    part["checksumSha256"] = json!(fingerprint(part));
    doc["reference"]["checksumSha256"] = json!(fingerprint(&json!([
        doc["chunks"][0]["checksumSha256"],
        doc["chunks"][1]["checksumSha256"]
    ])));
    assert_eq!(unpack(&q, &doc).unwrap_err().code, "INVALID_INPUT");
    q["requirements"][1] = duplicate;
    assert!(prepare(&q).is_err());
}
#[test]
fn invalid_limits_and_incomplete_evidence() {
    for (field, v) in [
        ("generation", 0),
        ("generation", 9_007_199_254_740_992u64),
        ("maximumChunkResults", 101),
        ("maximumChunkBytes", 1023),
        ("maximumChunkBytes", 245761),
    ] {
        let mut q = request(0);
        q[field] = json!(v);
        assert!(prepare(&q).is_err());
    }
    for field in [
        "workId",
        "audience",
        "target",
        "required",
        "deploymentRevision",
    ] {
        let mut q = request(1);
        q["requirements"][0].as_object_mut().unwrap().remove(field);
        assert!(prepare(&q).is_err());
    }
}
