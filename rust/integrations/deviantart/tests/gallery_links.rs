use serde_json::{Value, json};
use ubeeq_deviantart::folders::{gallery_index, public_url};

const ACCOUNT: &str = "Art-07";
const UUID: &str = "596187ab-8049-4c54-87e4-aebc4bd77980";
const LINK: &str = "https://www.deviantart.com/Art-07/gallery/0007";

#[test]
fn keep_only_the_verified_account_and_number() {
    let raw = " http://DeviantArt.com/%61rt-07/gallery/0007/old-name?private=dummy#discard ";
    for key in ["url", "public_url", "html_url"] {
        let link = public_url(ACCOUNT, UUID, &json!({(key):raw}), None).unwrap();
        assert_eq!(link.as_str(), LINK);
    }
    assert_eq!(
        public_url(ACCOUNT, UUID, &Value::Null, Some(raw))
            .unwrap()
            .as_str(),
        LINK
    );
    let newer = json!({"url":"invalid","public_url":raw,"html_url":"https://www.deviantart.com/Art-07/gallery/98"});
    assert_eq!(
        public_url(
            ACCOUNT,
            UUID,
            &newer,
            Some("https://www.deviantart.com/Art-07/gallery/123")
        )
        .unwrap()
        .as_str(),
        LINK
    );
}

#[test]
fn distinguish_folder_pages_from_account_fallbacks() {
    assert_eq!(
        gallery_index(ACCOUNT).unwrap().as_str(),
        "https://www.deviantart.com/Art-07/gallery"
    );
    assert!(public_url(ACCOUNT, UUID, &Value::Null, None).is_none());
    assert_eq!(
        public_url(
            ACCOUNT,
            "0007",
            &json!({"url":"https://www.deviantart.com/Art-07/gallery/7"}),
            None
        )
        .unwrap()
        .as_str(),
        LINK
    );
    for bad in [
        "",
        "..",
        "other/name",
        "wrong?user",
        "user#extra",
        &"x".repeat(129),
    ] {
        assert!(gallery_index(bad).is_none());
        assert!(public_url(ACCOUNT, bad, &Value::Null, Some(LINK)).is_none());
    }
}

#[test]
fn reject_unrelated_owners_or_origins_and_unverified_paths() {
    for bad in [
        "ftp://www.deviantart.com/Art-07/gallery/7",
        "https://www.deviantart.com.example.org/Art-07/gallery/7",
        "https://user:dummy@deviantart.com/Art-07/gallery/7",
        "https://deviantart.com:8443/Art-07/gallery/7",
        "https://deviantart.com/Other/gallery/7",
        "https://deviantart.com/Art-07%2Fgallery/7",
        "https://deviantart.com/%ff/gallery/7",
        "https://deviantart.com/Art-07/Gallery/7",
        "https://deviantart.com/Art-07/gallery/%37",
        "https://deviantart.com/Art-07/gallery",
        "https://deviantart.com/Art-07/gallery/folder-7",
        "https://deviantart.com/Art-07/gallery/7/name/extra",
        &format!("{LINK}?{}", "a".repeat(1000)),
    ] {
        assert!(public_url(ACCOUNT, UUID, &json!({"url":bad}), None).is_none());
        assert!(public_url(ACCOUNT, UUID, &Value::Null, Some(bad)).is_none());
    }
}
