use serde_json::{Value, json};
use ubeeq_deviantart_metadata::placement::{AccessReview, Error, verify_membership};

fn compare(row: &Value) -> Result<(), Error> {
    verify_membership(&json!(["a", "b"]), row, &json!({}))
}

#[test]
fn require_a_complete_list_and_agreement_between_all_sources() {
    let expected = json!(["a", "B"]);
    let summary = json!({"galleries":[{"folderid":"A"},{"uuid":"b","id":"B"}]});
    let row = json!({"submission":{"galleryids":["b","a"]}});
    for (one, two) in [
        (&summary, &row),
        (&summary, &json!({})),
        (&json!({"folderid":"b"}), &row),
    ] {
        assert_eq!(verify_membership(&expected, one, two), Ok(()));
    }
    for conflicting in [
        json!({"galleries":["a"]}),
        json!({"gallery_folders":[]}),
        json!({"galleryids":["a","b","c"]}),
        json!({"submission":{"galleries":["b"]}}),
        json!({"gallery_folder_id":"c"}),
        json!({"feature":true}),
    ] {
        assert_eq!(
            verify_membership(&expected, &summary, &conflicting),
            Err(Error::Changed)
        );
    }
    assert_eq!(compare(&json!({"folderid":"a"})), Err(Error::Incomplete));
    assert_eq!(compare(&json!({})), Err(Error::Incomplete));
}

#[test]
fn never_drop_invalid_or_unexpected_members() {
    for row in [
        json!({"galleries":["a","b",null]}),
        json!({"galleryids":"a,b"}),
        json!({"gallery_folders":["a","b",{"name":"unidentified"}]}),
        json!({"galleryids":["a","b","A"]}),
        json!({"collectionExternalIds":["a",{"uuid":"b","id":"other"}]}),
        json!({"galleryids":["a",{"folderid":"b","name":"Featured"}]}),
        json!({"galleryids":["a","b"],"submission":false}),
        json!({"galleryids":["a","b"],"has_more_galleries":true}),
        json!({"galleryids":["a","b"],"is_blocked":"unknown"}),
        json!({"galleryids":["a","b"],"tier_access":"locked"}),
    ] {
        assert!(compare(&row).is_err(), "{row}");
    }
    for bad in [
        json!(null),
        json!([]),
        json!(["a", "A"]),
        json!(["unsafe/path"]),
        json!([""]),
    ] {
        assert_eq!(
            verify_membership(&bad, &json!({}), &json!({})),
            Err(Error::InvalidSelection)
        );
    }
}
fn start() -> AccessReview {
    AccessReview::new(&json!([{"id":"paid","access":"premium"},{"id":"open","access":"regular"}]))
        .unwrap()
}
fn first() -> Value {
    json!({"results":[{"folderid":"top","premium_folder_data":{"type":"premium"},"subfolders":[{"uuid":"paid","parent_id":"top"}]}],
        "has_more":true,"next_offset":50})
}
fn second() -> Value {
    json!({"results":[{"id":"open"}],"has_more":false})
}

#[test]
fn check_both_pages_and_the_inherited_audience() {
    let check = start();
    assert_eq!(check.offset(), 0);
    let next = check.observe(&first()).unwrap().unwrap();
    assert_eq!(next.offset(), 50);
    assert!(next.observe(&second()).unwrap().is_none());
    let mut other = first();
    other["results"][0]["premium_folder_data"]["type"] = json!("watchers");
    assert_eq!(start().observe(&other).unwrap_err(), Error::Changed);
    let mut changed = second();
    changed["results"][0]["premium_folder_data"] = json!({"type":"paid"});
    assert_eq!(
        start()
            .observe(&first())
            .unwrap()
            .unwrap()
            .observe(&changed)
            .unwrap_err(),
        Error::Changed
    );
}

#[test]
fn refuse_unknown_restrictions_and_unresolved_parents() {
    for data in [
        json!(true),
        json!("premium"),
        json!({"type":"not-premium"}),
        json!({"future":true}),
    ] {
        let mut row = second();
        row["results"][0]["premium_folder_data"] = data;
        assert_eq!(
            start()
                .observe(&first())
                .unwrap()
                .unwrap()
                .observe(&row)
                .unwrap_err(),
            Error::Incomplete
        );
    }
    let mut flat = second();
    flat["results"][0]["parent_id"] = json!("paid");
    assert_eq!(
        start()
            .observe(&first())
            .unwrap()
            .unwrap()
            .observe(&flat)
            .unwrap_err(),
        Error::Incomplete
    );
    let mut nested = first();
    nested["results"][0]["subfolders"][0]["premium_folder_data"] = json!({"type":"regular"});
    assert!(
        start()
            .observe(&nested)
            .unwrap()
            .unwrap()
            .observe(&second())
            .unwrap()
            .is_none()
    );
}

#[test]
fn incomplete_and_duplicate_pages_never_complete_a_review() {
    for page in [
        json!({"results":[],"has_more":true,"next_offset":50}),
        json!({"results":[],"has_more":false}),
        json!({"results":[{"id":"open"}]}),
        json!({"results":[{"id":"open"},{"id":"PAID"}],"has_more":false}),
        json!({"results":[{"id":"open","subfolders":{}}],"has_more":false}),
    ] {
        assert!(
            start()
                .observe(&first())
                .unwrap()
                .unwrap()
                .observe(&page)
                .is_err()
        );
    }
    for bad in [
        json!([]),
        json!([{"id":"a","access":"unexpected"}]),
        json!([{"id":"a","access":"regular"},{"id":"A","access":"regular"}]),
    ] {
        assert_eq!(
            AccessReview::new(&bad).unwrap_err(),
            Error::InvalidSelection
        );
    }
}

#[test]
fn conflicting_access_and_reserved_folders_do_not_prove_access() {
    for field in [
        "is_premium",
        "is_watchers_only",
        "is_deleted",
        "is_featured",
        "is_blocked",
        "is_scraps",
        "access_type",
    ] {
        let mut row = second();
        row["results"][0][field] = if field == "access_type" {
            json!("premium")
        } else {
            json!(true)
        };
        assert!(
            start()
                .observe(&first())
                .unwrap()
                .unwrap()
                .observe(&row)
                .is_err(),
            "{field}"
        );
    }
    let first = AccessReview::new(&json!([{"id":"a","access":"watchers_only"}])).unwrap();
    let page = json!({"results":[{"folderid":"a","premium_folder_data":{"type":"watchers_only"}}],"has_more":false});
    assert!(first.observe(&page).unwrap().is_none());
}

#[test]
fn enforce_page_and_depth_budgets() {
    let mut review = start();
    for n in 1..200 {
        review = review
            .observe(&json!({"results":[],"has_more":true,"next_offset":n}))
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        review
            .observe(&json!({"results":[],"has_more":true,"next_offset":200}))
            .unwrap_err(),
        Error::Budget
    );
    let mut row = json!({"id":"open"});
    for n in 0..12 {
        row = json!({"id":format!("nest{n}"),"subfolders":[row]});
    }
    assert_eq!(
        start()
            .observe(&json!({"results":[row],"has_more":false}))
            .unwrap_err(),
        Error::Budget
    );
}
