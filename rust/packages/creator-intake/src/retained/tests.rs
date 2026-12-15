use super::*;

fn new_row() -> Value {
    json!({"id":"creator","instanceId":"instance","homeCellId":"cell","dataHomeRegion":"region",
        "dataHomeAssignedAt":"2026-01-01T00:00:00.000Z","routingRevision":1,"subjectId":"actor",
        "displayName":"Creator","handle":"new"})
}

#[test]
fn duplicate_or_foreign_seeds_cannot_become_a_cohort() {
    let row = new_row();
    let seed = |value| Seed {
        kind: "settings",
        key: "state",
        value,
    };
    for invalid in [
        json!([]),
        json!({"creatorId":"other"}),
        json!({"tenantId":null}),
        json!({"tenantId":"other"}),
        json!({"integer":9007199254740993_u64}),
    ] {
        assert!(matches!(
            NewCreator(&row).retained("tenant", &[seed(invalid)], |_| true),
            Err(SeedError::InvalidEntity)
        ));
    }
    assert!(matches!(
        NewCreator(&row).retained("tenant", &[seed(json!({})), seed(json!({}))], |_| true),
        Err(SeedError::DuplicateAddress)
    ));
    for tenant in ["", &"🌍".repeat(101)] {
        assert!(matches!(
            NewCreator(&row).retained(tenant, &[], |_| true),
            Err(SeedError::InvalidScope)
        ));
    }
}

#[test]
fn no_partial_plan_when_a_physical_record_cannot_fit() {
    let row = new_row();
    let seed = Seed {
        kind: "preferences",
        key: "initial",
        value: json!({"value":"🐾".repeat(61_000)}),
    };
    for rejected in ["cohort", "header", "part"] {
        let result = NewCreator(&row).retained("tenant", std::slice::from_ref(&seed), |record| {
            if record["value"].get("json").is_some() {
                return false;
            }
            match rejected {
                "cohort" => record["key"] != "cohort",
                "header" => record["value"]["encoding"]["format"] != "json-utf8-chunks-v1",
                _ => record["value"]["index"] != 1,
            }
        });
        assert!(matches!(result, Err(SeedError::PhysicalLimit)));
    }
    let plan = NewCreator(&row)
        .retained("tenant", &[seed], |record| {
            record["value"].get("json").is_none()
        })
        .unwrap();
    assert_eq!(plan.host_records.len(), 5);
    assert_eq!(plan.host_records[4]["value"]["inventory"]["count"], 4);
    assert_eq!(plan.creator["contentAuthority"], "retained-v1");
    assert!(row.get("contentAuthority").is_none());
}

#[test]
#[ignore = "run with scripts/verify-creator-intake-rust-parity.mjs"]
fn compare_retained_birth() {
    let cases: Vec<Value> = serde_json::from_slice(
        &std::fs::read(std::env::var("RETAINED_BIRTH_CASES").unwrap()).unwrap(),
    )
    .unwrap();
    assert!(cases.len() >= 4);
    for case in cases {
        let seeds = case["seeds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| Seed {
                kind: row["kind"].as_str().unwrap(),
                key: row["key"].as_str().unwrap(),
                value: row["value"].clone(),
            })
            .collect::<Vec<_>>();
        let plan = NewCreator(&case["request"])
            .retained(case["tenant"].as_str().unwrap(), &seeds, |candidate| {
                case["chunked"] != true
                    || candidate["value"]["encoding"]["format"] != "json-utf8-inline-v1"
            })
            .unwrap();
        assert_eq!(plan.creator, case["creator"]);
        assert_eq!(
            plan.host_records.len(),
            case["rows"].as_object().unwrap().len()
        );
        for row in plan.host_records {
            let id = row["id"].as_str().unwrap();
            let expected = &case["rows"][id];
            assert!(expected.is_object(), "unexpected physical identifier {id}");
            assert!(
                row == *expected,
                "different retained storage envelope for {id}"
            );
        }
    }
}
