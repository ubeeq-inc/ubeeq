use serde_json::{Value, json};
use ubeeq_collection_release::{InvalidInput, Readiness, destination_key, evaluate, instant};

const NOW: &str = "2026-02-02T06:00:00.500Z";

fn requirement(id: &str, work: &str, required: bool) -> Value {
    json!({"publicationId":id,"resultId":id,"kind":"native","required":required,"workId":work,
        "target":{"provider":"web","accountId":"a","connectionId":"c","targetId":"t","postType":"work"},
        "audience":"private","contentRevision":"5","collectionRevision":"2","placementId":"p"})
}
fn observation(copy: &Value) -> Value {
    let mut row = copy.clone();
    row["releaseId"] = json!("current");
    row["state"] = json!("confirmed");
    row["observedAt"] = json!(NOW);
    row["evidence"] = json!({"kind":"native","publishedAt":"2026-02-02T06:30:00+01:00",
        "availableAt":NOW,"publicationLive":true,"placementConfirmed":true,
        "audienceAvailable":true,"reference":"observed","durableUrl":"https://example.test/work"});
    row
}
fn check<'a>(
    copies: &'a [Value],
    evidence: &[Value],
    links: &'a [Value],
) -> Result<Readiness<'a>, InvalidInput> {
    evaluate(
        "current",
        copies,
        evidence,
        &json!({"mode":"all_required"}),
        links,
        instant(NOW).unwrap(),
    )
}

#[test]
fn complete_work_counts_all_selected_copies() {
    let copies = [
        requirement("a", "one", true),
        requirement("b", "one", true),
        requirement("c", "two", false),
    ];
    let observations = [
        observation(&copies[2]),
        observation(&copies[0]),
        observation(&copies[1]),
    ];
    let report = check(&copies, &observations, &[]).unwrap();
    assert_eq!(
        report.to_json(),
        json!({"ready":true,"confirmedResultIds":["a","b","c"],"requiredResultCount":2,
        "confirmedRequiredResultCount":2,"expectedWorkCount":1,"confirmedWorkCount":1,"holds":[]})
    );
    let partial = check(&copies, &observations[..2], &[]).unwrap();
    assert!(!partial.ready);
    assert_eq!(partial.confirmed_work_count, 0);
    assert_eq!(partial.missing_result_ids, ["b"]);
    assert_eq!(partial.holds[0]["code"], "PUBLICATION_PENDING");
}

#[test]
fn a_link_adds_specific_optional_copies_in_link_order() {
    let copies = [
        requirement("a", "one", true),
        requirement("b", "two", false),
        requirement("c", "three", false),
    ];
    let dest = destination_key(&copies[0]["target"]).unwrap();
    let links = [json!({"destinationKey":dest,"label":"Read","resultIds":["c","absent","b"]})];
    let mut b = observation(&copies[1]);
    b["state"] = json!("unknown");
    let mut c = observation(&copies[2]);
    c["audience"] = json!("public");
    let result = check(&copies, &[observation(&copies[0]), b, c], &links).unwrap();
    assert_eq!(result.missing_result_ids, ["c", "b"]);
    assert_eq!(result.blocked_link_destinations, [dest]);
    assert_eq!(result.expected_work_count, 3);
    assert_eq!(result.confirmed_work_count, 1);
    assert_eq!(
        result
            .holds
            .iter()
            .map(|h| h["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["LINK_NOT_READY", "SOURCE_CHANGED", "OUTCOME_UNKNOWN"]
    );
}

#[test]
fn an_out_of_scope_or_ambiguous_receipt_never_confirms_a_copy() {
    let copies = [requirement("a", "one", true)];
    let live = observation(&copies[0]);
    let mut second = live.clone();
    second["releaseId"] = json!("elsewhere");
    assert!(!check(&copies, &[second.clone()], &[]).unwrap().ready);
    assert!(
        check(&copies, &[live.clone(), second.clone()], &[])
            .unwrap()
            .ready
    );
    second["releaseId"] = json!("current");
    second["state"] = json!("failed");
    for records in [[second.clone(), live.clone()], [live, second]] {
        let result = check(&copies, &records, &[]).unwrap();
        assert!(result.confirmed_result_ids.is_empty());
        assert_eq!(result.holds[0]["code"], "PUBLICATION_PENDING");
    }
}

#[test]
fn invalid_manifest_or_link_is_rejected_before_reconciliation() {
    let mut row = requirement("id", "work", true);
    assert_eq!(
        check(&[row.clone(), row.clone()], &[], &[]),
        Err(InvalidInput)
    );
    let link = json!({"label":"Open","destinationKey":"missing","resultIds":["id","id"]});
    assert_eq!(check(&[row.clone()], &[], &[link]), Err(InvalidInput));
    row["target"]["provider"] = json!("x".repeat(1001));
    assert_eq!(check(&[row], &[], &[]), Err(InvalidInput));
}
#[test]
fn links_must_be_durable_and_ready_at_the_cutoff() {
    let copies = [requirement("id", "one", true)];
    let links = [
        json!({"label":"Post","destinationKey":destination_key(&copies[0]["target"]).unwrap(),"resultIds":["id"]}),
    ];
    let mut row = observation(&copies[0]);
    row["evidence"]["durableUrl"] = json!("https://example.test/work?token=fixture");
    let result = check(&copies, &[row.clone()], &links).unwrap();
    assert!(!result.ready);
    assert_eq!(result.confirmed_result_ids, ["id"]);
    assert_eq!(result.holds.len(), 1);
    assert_eq!(result.holds[0]["code"], "LINK_NOT_READY");
    row["evidence"]["availableAt"] = json!("2026-02-02T06:00:00.501Z");
    assert!(!check(&copies, &[row], &[]).unwrap().ready);
}
#[test]
fn timestamps_have_explicit_offsets_and_valid_civil_fields() {
    assert_eq!(instant("2026-02-02T07:00:00.5+01:00"), instant(NOW));
    for malformed in [
        "2026-02-02T06:00:00",
        "2026-02-29T06:00:00Z",
        "2026-02-02T05:59:60Z",
        "2026-02-02T06:00:00.5000Z",
        "2026-02-02T06:00:00z",
        "2026-02-02T06:00:00+24:00",
    ] {
        assert!(instant(malformed).is_none(), "{malformed}");
    }
}

#[test]
fn baseline_keeps_confirmed_history_but_needs_an_unambiguous_owner_per_copy() {
    use ubeeq_collection_release::exposure::initialize;
    let proof = |r: &Value| {
        let mut o = observation(r);
        o["releaseId"] = json!("baseline");
        o
    };
    let now = instant(NOW).unwrap();
    let a = requirement("a", "one", true);
    let b = requirement("b", "one", true);
    let mut another = requirement("c", "two", true);
    let before = initialize(
        "t",
        "viewer",
        "album",
        true,
        &[a.clone(), another.clone()],
        &[proof(&a), observation(&another)],
        now,
    )
    .unwrap();
    assert_eq!(before["initialized"], false);
    assert_eq!(before["releasedWorkIds"], json!(["one"]));
    assert_eq!(before["evidence"][0]["evidenceReference"], "observed");
    assert_eq!(before["initialReleaseId"], "historical-baseline");
    let duplicate = initialize(
        "t",
        "viewer",
        "album",
        true,
        &[a.clone(), b.clone()],
        &[proof(&a), proof(&b)],
        now,
    );
    assert!(duplicate.is_err());
    another["target"]["targetId"] = json!("second");
    let after = initialize(
        "t",
        "viewer",
        "album",
        true,
        &[a.clone(), another.clone()],
        &[proof(&another), proof(&a)],
        now,
    )
    .unwrap();
    assert_eq!(after["initialized"], true);
    assert_eq!(after["releasedWorkIds"], json!(["one", "two"]));
}
