use serde_json::{Value, json};
use ubeeq_deviantart::inventory::{Error, gallery_page, gallery_url, verified_count};

#[test]
fn address_is_bound_to_one_account_and_one_folder() {
    let url = gallery_url("folder-9", "Artist_1", 24).unwrap();
    assert_eq!(
        url.as_str(),
        "https://www.deviantart.com/api/v1/oauth2/gallery/folder-9?username=Artist_1&mature_content=true&with_session=true&offset=24&limit=24"
    );
    for key in [
        "",
        " 1",
        "..",
        "x/y",
        "a%2fb",
        "a?offset=0",
        "https://unit.invalid",
        "a#b",
        "a@b",
        &"a".repeat(129),
    ] {
        assert_eq!(gallery_url(key, "owner", 0), Err(Error::Identity));
        assert_eq!(gallery_url("g", key, 0), Err(Error::Identity));
    }
    for alias in ["all", "ALL", "Folders", "folders"] {
        assert_eq!(gallery_url(alias, "owner", 0), Err(Error::Identity));
    }
    assert_eq!(gallery_url("folder", "owner", u64::MAX), Err(Error::Cursor));
}

#[test]
fn pages_keep_order_duplicates_and_title_defaults_without_media_or_grants() {
    for key in ["results", "metadata", "deviations", "items"] {
        let mut data = json!({"has_more":true, "next_offset":"48", "next":"https://unit.invalid"});
        data[key] = json!([
            {"deviationid":" a ","id":"other","title":" First ","content":{"src":"https://private.invalid"}},
            {"uuid":"b", "title":null},
            {"id":"a","title":"Second", "token":"fixture"},
            {"deviationid":" ", "uuid":"c","title":"  "}
        ]);
        let page = gallery_page(&data, 24).unwrap();
        assert_eq!(page.next, Some(48));
        assert_eq!(
            page.items
                .iter()
                .map(|row| (row.id.as_str(), row.title.as_str()))
                .collect::<Vec<_>>(),
            [
                ("a", "First"),
                ("b", "Untitled DeviantArt work"),
                ("a", "Second"),
                ("c", "Untitled DeviantArt work")
            ]
        );
    }
    for flag in [json!(false), json!(0), json!("false")] {
        let page =
            gallery_page(&json!({"results":[],"has_more":flag,"next_offset":999}), 48).unwrap();
        assert!(page.items.is_empty() && page.next.is_none());
    }
}

#[test]
fn invalid_entries_and_truncated_pages_cannot_become_empty_snapshots() {
    for payload in [
        json!({}),
        json!({"results":false,"items":[]}),
        json!({"results":{}}),
    ] {
        assert_eq!(gallery_page(&payload, 0).err(), Some(Error::Page));
    }
    for row in [
        Value::Null,
        json!({}),
        json!({"uuid":" "}),
        json!({"id":"x/y"}),
        json!({"deviationid":12}),
    ] {
        assert_eq!(
            gallery_page(&json!({"results":[{"id":"a"},row]}), 0).err(),
            Some(Error::Identity)
        );
    }
    assert_eq!(
        gallery_page(&json!({"results":vec![json!({"id":"a"});25]}), 0).err(),
        Some(Error::Budget)
    );
    assert_eq!(
        gallery_page(
            &json!({"results":[{"id":"a","title":"a".repeat(16_385)}]}),
            0
        )
        .err(),
        Some(Error::Budget)
    );
}

#[test]
fn cursors_must_be_numeric_bounded_and_strictly_advance() {
    for offset in [
        Value::Null,
        json!(""),
        json!(false),
        json!(-1),
        json!(22),
        json!("24"),
        json!(24.5),
        json!("https://unit.invalid"),
        json!(9_007_199_254_740_992u64),
    ] {
        assert_eq!(
            gallery_page(
                &json!({"results":[],"has_more":true,"next_offset":offset}),
                24
            )
            .err(),
            Some(Error::Cursor)
        );
    }
    for flag in [json!(2), json!("maybe"), Value::Null, json!({})] {
        assert_eq!(
            gallery_page(&json!({"results":[],"has_more":flag,"next_offset":25}), 24).err(),
            Some(Error::Cursor)
        );
    }
    assert_eq!(
        gallery_page(
            &json!({"results":[],"has_more":"true","next_offset":"25"}),
            24
        )
        .unwrap()
        .next,
        Some(25)
    );
}

#[test]
fn only_explicit_sizes_can_establish_zero() {
    for value in [json!(0), json!("0"), json!(0.0)] {
        assert_eq!(verified_count(&value), Some(0));
    }
    assert_eq!(verified_count(&json!(" 42 ")), Some(42));
    assert_eq!(
        verified_count(&json!(9007199254740991u64)),
        Some(9007199254740991)
    );
    for value in [
        Value::Null,
        json!(""),
        json!("  "),
        json!("0x0"),
        json!(false),
        json!(true),
        json!([]),
        json!({}),
        json!(1.5),
        json!(-1),
        json!("NaN"),
        json!(9007199254740992u64),
    ] {
        assert_eq!(verified_count(&value), None);
    }
}
