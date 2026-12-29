use serde_json::{Value, json};
use ubeeq_deviantart::folders::{Creation, Error, Present, Probe, Progress, Scan, removed};
const ROOT: &str = "https://www.deviantart.com/api/v1/oauth2/gallery/";

#[test]
fn creation_needs_an_explicit_regular_kind_and_a_well_formed_form() {
    let parent = "abcdefab-1234-abcd-eeee-0123456789aB";
    let draft = Creation::new(
        "regular",
        " \u{feff}Birds + trees & 海 ",
        Some("small %\n*"),
        Some(parent),
    )
    .unwrap();
    assert_eq!(draft.url().as_str(), format!("{ROOT}folders/create"));
    assert_eq!(
        draft.form(),
        format!(
            "folder=Birds+%2B+trees+%26+%E6%B5%B7&description=small+%25%0A*&parent_folderid={parent}"
        )
    );
    for kind in ["premium", "watchers_only", "", "public", "REGULAR"] {
        assert!(matches!(
            Creation::new(kind, "A", None, None),
            Err(Error::Unsupported)
        ));
    }
    for name in [
        "",
        "  ",
        "\u{feff}",
        "A\t",
        "\nA",
        "A\u{7f}",
        "a\0b",
        &"🌲".repeat(26),
    ] {
        assert!(matches!(
            Creation::new("regular", name, None, None),
            Err(Error::InvalidName)
        ));
    }
    assert!(Creation::new("regular", &"🌲".repeat(25), Some(&"🌲".repeat(5000)), None).is_ok());
    assert!(matches!(
        Creation::new("regular", "A", Some(&"🌲".repeat(5001)), None),
        Err(Error::Description)
    ));
    for id in ["", "bad", "abcdefab-1234-abcd-eeee-0123456789ag"] {
        assert!(matches!(
            Creation::new("regular", "A", None, Some(id)),
            Err(Error::Parent)
        ));
    }
}

#[test]
fn creation_receipts_are_minimal_and_fail_closed_on_ambiguous_success() {
    let draft = || Creation::new("regular", " New ", None, None).unwrap();
    assert_eq!(draft().form(), "folder=New");
    for field in ["folderid", "uuid", "id"] {
        let value = json!({field:" f-1 ", "extra":"ignored"});
        let saved = draft().receipt(&value).unwrap();
        assert_eq!((saved.id, saved.name), ("f-1", "New"));
    }
    let reply = json!({"folderid":"abc","id":"22","name":" Changed "});
    let saved = draft().receipt(&reply).unwrap();
    assert_eq!((saved.id, saved.name), ("abc", "Changed"));
    for value in [
        json!(null),
        json!({}),
        json!({"id":1}),
        json!({"id":"../x"}),
        json!({"id":"1","success":false}),
        json!({"id":"x","error":"invalid"}),
        json!({"id":"x","status":"error"}),
        json!({"id":"x","name":"a\nb"}),
    ] {
        assert!(matches!(draft().receipt(&value), Err(Error::Unconfirmed)));
    }
}

fn scan() -> Scan<'static> {
    Scan::new("Artist_1", "F-42").unwrap()
}
fn empty() -> Value {
    json!({"folderid":"f-42","name":"Autumn","size":"0"})
}
fn page(rows: Value) -> Value {
    json!({"results":rows,"has_more":false})
}
fn found(row: Value) -> Present<'static> {
    let Progress::Present(found) = scan().advance(&page(json!([row]))).unwrap() else {
        panic!()
    };
    found
}
fn probe() -> Probe<'static> {
    found(empty()).probe().unwrap()
}

#[test]
fn three_fixed_requests_use_the_bound_folder_and_account() {
    for key in [
        "",
        "..",
        "/",
        "a?x=1",
        "a+b",
        "user@host",
        "%2e%2e",
        "a b",
        "a\nb",
        "https://unit.invalid",
        &"a".repeat(129),
    ] {
        assert!(Scan::new(key, "folder").is_err());
        assert!(Scan::new("artist", key).is_err());
    }
    for key in ["ALL", "Folders", "featured", "scraps"] {
        assert!(Scan::new("artist", key).is_err());
    }
    let first = scan();
    assert_eq!(
        first.url().as_str(),
        format!(
            "{ROOT}folders?username=Artist_1&calculate_size=true&with_session=true&mature_content=true&filter_empty_folder=false&offset=0&limit=50"
        )
    );
    let Progress::Next(next) = first
        .advance(&json!({"results":[{"id":"other"}],"has_more":true,"next_offset":"50"}))
        .unwrap()
    else {
        panic!()
    };
    assert!(next.url().as_str().ends_with("&offset=50&limit=50"));
    let Progress::Present(found) = next
        .advance(&page(json!([{"id":"root","subfolders":[empty()]}])))
        .unwrap()
    else {
        panic!()
    };
    let request = found.probe().unwrap();
    assert_eq!(
        request.url().as_str(),
        format!(
            "{ROOT}F-42?username=Artist_1&mature_content=true&with_session=true&limit=1&offset=0"
        )
    );
    let url = request.removal_url(&page(json!([]))).unwrap();
    assert_eq!(url.as_str(), format!("{ROOT}folders/remove/F-42"));
    assert_eq!(removed(&json!({"success":true})), Ok(()));
}

#[test]
fn a_later_child_overrides_an_empty_count_and_a_missing_parent_is_inconclusive() {
    for key in ["parent", "parent_folderid", "parent_id"] {
        let child = page(json!([{"id":"child",key:"F-42"}]));
        assert!(matches!(scan().advance(&child), Err(Error::Catalogue)));
        let Progress::Next(next) = scan()
            .advance(&json!({"results":[empty()],"has_more":true,"next_offset":1}))
            .unwrap()
        else {
            panic!()
        };
        let Progress::Present(found) = next.advance(&child).unwrap() else {
            panic!()
        };
        assert!(matches!(found.probe(), Err(Error::HasChildren)));
    }
    let mut row = empty();
    row["subfolders"] = json!([{"id":"nested","parent":"other"}]);
    assert!(matches!(found(row).probe(), Err(Error::HasChildren)));
    assert!(matches!(
        scan().advance(&page(json!([{"uuid":"other"}]))),
        Ok(Progress::Missing)
    ));
}

#[test]
fn no_incomplete_or_unbounded_catalogue_can_prove_absence_or_emptiness() {
    for value in [
        json!(null),
        json!({}),
        json!({"results":[]}),
        json!({"results":[],"has_more":"false"}),
        json!({"has_more":false,"results":{} }),
        page(json!([null])),
        page(json!([{"id":"bad/url"}])),
        page(json!([{"id":"x","subfolders":{}}])),
        page(json!([{"folderid":"x","parent":false}])),
        page(json!([empty(),{"id":"F-42"}])),
        json!({"results":[],"has_more":true,"next_offset":0}),
        json!({"results":[],"has_more":true,"next_offset":true}),
        json!({"results":[],"has_more":false,"error":"expired"}),
    ] {
        assert!(scan().advance(&value).is_err(), "{value}");
    }
    let mut row = empty();
    for n in 0..11 {
        row = json!({"id":n.to_string(),"subfolders":[row]});
    }
    assert!(matches!(
        scan().advance(&page(json!([row]))),
        Err(Error::Budget)
    ));
    assert!(matches!(
        scan().advance(&page(Value::Array(vec![json!({"id":"x"}); 51]))),
        Err(Error::Budget)
    ));
    let mut current = scan();
    for n in 1..200 {
        let Progress::Next(next) = current
            .advance(&json!({"results":[],"has_more":true,"next_offset":n}))
            .unwrap()
        else {
            panic!()
        };
        current = next;
    }
    assert!(matches!(
        current.advance(&json!({"results":[],"has_more":true,"next_offset":200})),
        Err(Error::Budget)
    ));
}

#[test]
fn default_folders_unknown_counts_and_partial_contents_block_removal() {
    for name in ["Featured", " SCRAPS ", "all"] {
        assert!(matches!(
            found(json!({"id":"f-42","name":name,"size":0})).probe(),
            Err(Error::Reserved)
        ));
    }
    assert!(matches!(
        found(json!({"id":"F-42","size":0})).probe(),
        Err(Error::Unverified)
    ));
    for size in [
        json!(null),
        json!(" "),
        json!(false),
        json!(-1),
        json!(0.1),
        json!([]),
    ] {
        assert!(matches!(
            found(json!({"id":"f-42","name":"Art","size":size})).probe(),
            Err(Error::UnknownSize)
        ));
    }
    assert!(matches!(
        found(json!({"id":"f-42","name":"Art","size":1})).probe(),
        Err(Error::NotEmpty)
    ));
    for response in [
        page(json!([{}])),
        page(json!([null])),
        json!({}),
        json!({"results":[]}),
        json!({"results":[],"has_more":0}),
        json!({"has_more":false,"results":null}),
        json!({"results":[],"has_more":true}),
        json!({"error":"gone","results":[],"has_more":false}),
    ] {
        assert_eq!(probe().removal_url(&response), Err(Error::Unverified));
    }
    for receipt in [
        json!({}),
        json!({"success":false}),
        json!({"success":1}),
        json!({"success":"true"}),
        json!({"success":true,"status":"error"}),
    ] {
        assert_eq!(removed(&receipt), Err(Error::Unconfirmed));
    }
}
