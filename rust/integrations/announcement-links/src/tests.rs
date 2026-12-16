use super::*;
use serde_json::json;
fn site(native: &[String]) -> Site<'_> {
    Site {
        origin: "https://studio.example/",
        creator_slug: "music + video",
        native,
        collection_provider: "local",
    }
}

#[test]
fn publication_priority_and_escaped_native_location() {
    let native = ["local".into()];
    let site = site(&native);
    let work = json!({"workId":"w","slug":"a/b?🪐"});
    let rows = json!([
        {"workId":"w","destination":"external","status":"live","updatedAt":"2024","remoteUrl":"https://news.example/w"},
        {"workId":"w","destination":"local","status":"live","updatedAt":"2025"},
        {"workId":"w","destination":"external","status":"removed","updatedAt":"2026","remoteUrl":"https://news.example/gone"},
        {"workId":"other","status":"live","destination":"external","updatedAt":"2027","remoteUrl":"https://news.example/x"},
        {"workId":"w","destination":"external","status":"live","updatedAt":"2028","remoteUrl":"https://user:pass@news.example/y"}]);
    let current = rows.as_array().unwrap();
    let link = site.work(&work, None, current).unwrap();
    assert_eq!(link.platform, "local");
    assert_eq!(
        link.url,
        "https://studio.example/creators/music%20%2B%20video/works/a%2Fb%3F%F0%9F%AA%90"
    );
    let url = "https://zone.b-cdn.net/sound";
    assert_eq!(site.work(&work, Some(url), current).unwrap().url, url);
    assert_eq!(
        site.work(&work, None, &current[..1]).unwrap().platform,
        "external"
    );
}
#[test]
fn invalid_web_links_and_foreign_relative_paths_are_rejected() {
    for url in [
        "javascript:alert(0)",
        "/creators/other",
        "//example.test",
        "file://work/page",
        "https://x/a\nb",
        "https://account@host.example/a",
    ] {
        assert!(candidate("external", url, false).is_none(), "{url:?}");
    }
    assert!(candidate("local", "/creators/users", true).is_some());
    assert!(candidate("local", "/other/users", true).is_none());
    assert!(
        candidate(
            "local",
            &format!("https://example/{}", "🌍".repeat(245)),
            true
        )
        .is_none()
    );
}
#[test]
fn selected_assets_and_current_connections_only() {
    let rows = json!([
        {"assetId":"a","platform":"x","externalAccountId":"foreign","syncStatus":"active","externalUrl":"https://other.example"},
        {"assetId":"a","platform":"x","externalAccountId":"current","syncStatus":"missing","externalUrl":"https://other.example"},
        {"assetId":"b","platform":"x","externalAccountId":"current","syncStatus":"active","externalUrl":"https://other.example"},
        {"assetId":"a","platform":"x","externalAccountId":"current","syncStatus":"active","externalUrl":"https://news.example/selected"}]);
    let values = rows.as_array().unwrap().iter().collect::<Vec<_>>();
    assert!(external("w", &["a"], &["current"], &values[..3]).is_none());
    assert_eq!(
        external("w", &["a"], &["current"], &values).unwrap().url,
        "https://news.example/selected"
    );
}
#[test]
fn collection_and_scoped_discord_delivery() {
    let mut c = json!({"slug":"set","status":"published","visibility":"private"});
    let site = site(&[]);
    assert_eq!(site.collection(&c), None);
    c["visibility"] = json!("public");
    assert_eq!(
        site.collection(&c).unwrap().url,
        "https://studio.example/creators/music%20%2B%20video/collections/set"
    );
    let legacy = json!({"status":"sent","creatorIdentityId":"c","remoteUrl":"https://groups.example/old","updatedAt":"2024",
        "discordPublication":{"title":"Set","mode":"collection","works":[{"workId":"w"}]}});
    let mut explicit = legacy.clone();
    explicit["discordPublication"]["sourceCollectionId"] = json!("someone-else");
    explicit["remoteUrl"] = json!("https://groups.example/new");
    explicit["updatedAt"] = json!("2025");
    let find = |c: &str, items: &[&Value], works: &[String]| {
        delivery(c, "set", "Set", works, items.iter().copied())
    };
    let works = ["w".to_owned()];
    assert!(find("other", &[&legacy], &works).is_none());
    assert!(find("c", &[&legacy], &[]).is_none());
    assert_eq!(
        find("c", &[&legacy, &explicit], &works).unwrap().url,
        "https://groups.example/old"
    );
    explicit["discordPublication"]["sourceCollectionId"] = json!("set");
    assert_eq!(
        find("c", &[&legacy, &explicit], &works).unwrap().url,
        "https://groups.example/new"
    );
}

#[test]
fn playback_requires_a_bound_public_connection() {
    let origin = json!({"platform":"bunny","integrationAccountId":"acct","remoteId":"00000000-1111-2222-3333-444444444444"});
    let mut connection = json!({"creatorId":"creator","id":"acct","service":"stream","state":"connected","resource":"1234"});
    let link = |c: &Value| bunny::playback("creator", &origin, Some(c));
    assert_eq!(
        link(&connection).unwrap().unwrap(),
        "https://player.mediadelivery.net/play/1234/00000000-1111-2222-3333-444444444444"
    );
    connection["resource"] = json!("01234");
    assert_eq!(link(&connection), Err(Error::InvalidLink));
    connection["signedPlayback"] = json!(true);
    assert_eq!(link(&connection), Ok(None));
    connection["creatorId"] = json!("other");
    assert_eq!(link(&connection), Err(Error::WrongBinding));
}

#[test]
fn public_storage_path_uses_segment_encoding() {
    let mut origin =
        json!({"platform":"bunny","integrationAccountId":"acct","remoteId":"A/B & O'Hara.JPG/"});
    let mut c = json!({"creatorId":"c","id":"acct","service":"storage","state":"connected","cdnHostname":"media.b-cdn.net"});
    let lookup = |o: &Value, c: &Value| bunny::playback("c", o, Some(c));
    assert_eq!(
        lookup(&origin, &c).unwrap().unwrap(),
        "https://media.b-cdn.net/A/B%20%26%20O'Hara.JPG"
    );
    for key in [
        "a/../x", "a//b", "%2F", "/a", "a?secret", "a#hash", "a\\b", "./x",
    ] {
        origin["remoteId"] = json!(key);
        assert_eq!(lookup(&origin, &c), Err(Error::InvalidLink));
    }
    origin["remoteId"] = json!("asset");
    c["cdnHostname"] = json!("media.b-cdn.net.other");
    assert_eq!(lookup(&origin, &c), Err(Error::InvalidLink));
}
