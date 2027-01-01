use serde_json::json;
use std::net::IpAddr;
use ubeeq_wordpress_contracts::{
    capabilities, differences, post_snapshot,
    site::{Rejection, SiteHost},
};

fn address(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn method_and_editor_permissions_are_distinct() {
    let routes = json!({
        "/wp/v2/posts":{"methods":["GET"],"endpoints":[null,{"methods":["POST"]}]},
        "/wp/v2/pages":{"methods":"GET"},
        "/wp/v2/media":{"methods":["POST"]},
        "/wp/v2/tags":{"endpoints":[{"methods":["POST"]}]}
    });
    let c = capabilities(
        &json!({"capabilities":{
            "edit_posts":true,"edit_pages":true,"publish_posts":true,"manage_categories":true
        }}),
        &routes,
    );
    assert_eq!(
        c,
        json!({
            "postsRead":true, "postsWrite":true, "pagesRead":false, "pagesWrite":false,
            "mediaUpload":false, "categoriesWrite":false, "tagsWrite":true,
            "schedule":true, "authorAssignment":false, "featuredMedia":true, "blockFormat":true,
            "classicHtmlFormat":true, "webhookAdapter":false
        })
    );
    assert_eq!(capabilities(&json!(null), &routes)["postsWrite"], false);
}

#[test]
fn preserves_editable_fields_and_hides_unrelated_metadata() {
    let value = post_snapshot(&json!({
        "title":{"raw":"","rendered":"stale"},"slug":"journal","excerpt":{"rendered":"an excerpt"},
        "content":{"raw":"<!-- wp:paragraph --><p>Body</p>","rendered":"Body"},
        "status":"draft","date_gmt":"2026-01-08T00:01:00","date":"local",
        "author":12.0,"categories":[1,"2",1,2.0,false,1.25,-1],"tags":null,
        "featured_media":0,"meta":{"internal":"omit"}
    }));
    assert_eq!(
        serde_json::to_string(&value).unwrap(),
        r#"{"title":"","slug":"journal","excerpt":"an excerpt","content":"<!-- wp:paragraph --><p>Body</p>","status":"draft","date":"2026-01-08T00:01:00","author":12,"categories":[1,1,2,-1],"tags":[]}"#
    );
}

#[test]
fn compare_in_contract_order_including_absent_values() {
    let local = post_snapshot(&json!({"author":9,"tags":[2,1],"featured_media":-1}));
    let remote = post_snapshot(&json!({"tags":[1,2],"featured_media":14}));
    assert_eq!(
        differences(&local, &remote),
        vec![
            json!({"field":"author","local":9}),
            json!({"field":"tags","local":[2,1],"remote":[1,2]}),
            json!({"field":"featuredMediaId","remote":14})
        ]
    );
    assert!(differences(&local, &local).is_empty());
}

#[test]
fn only_an_unambiguous_https_host_survives_parsing() {
    let name =
        SiteHost::parse("HTTPS://BÜCHER.example.:443/private/@path?next=another.example#value")
            .unwrap();
    assert_eq!(name, SiteHost::Domain("xn--bcher-kva.example".into()));
    for url in [
        "",
        "https:",
        "https:blog.example",
        "https:///blog.example",
        "https://@blog.example",
        "https://bad_name.example",
        "https://a..example",
        "https://-bad.example",
        "https://bad-.example",
        "https://bad.example..",
        "https://blog.example\\@other.example",
    ] {
        assert_eq!(SiteHost::parse(url), Err(Rejection::InvalidUrl), "{url}");
    }
    for url in [
        "http://blog.example",
        "https://blog.example:8443",
        "https://actor@blog.example",
        "https://a:b@blog.example/",
        "ftp://blog.example",
    ] {
        assert_eq!(SiteHost::parse(url), Err(Rejection::StandardHttpsRequired));
    }
}

#[test]
fn rejects_non_public_names_and_literals_before_resolution() {
    for host in [
        "localhost",
        "localhost.",
        "x.LOCALHOST",
        "admin",
        "printer.local",
        "a.internal",
        "127.1",
        "0x7f000001",
        "2130706433",
        "[::1]",
        "[::ffff:8.8.8.8]",
        "[fc00::1]",
        "169.254.169.254",
        "100.64.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.2",
        "198.51.100.2",
        "203.0.113.99",
        "192.0.2.1",
        "224.0.0.1",
        "255.255.255.255",
        "[2001:db8::1]",
    ] {
        assert_eq!(
            SiteHost::parse(&format!("https://{host}/")),
            Err(Rejection::PrivateHost),
            "{host}"
        );
    }
}

#[test]
fn every_answer_must_be_usable_and_literals_must_not_change() {
    let name = SiteHost::parse("https://blog.example").unwrap();
    let v4 = address("8.8.8.8");
    let v6 = address("2606:4700:4700::1111");
    assert_eq!(name.check_answers(&[v4, v6]), Ok(()));
    let unavailable = Err(Rejection::UnavailableAddress);
    assert_eq!(name.check_answers(&[]), unavailable);
    for ip in [
        "0.0.0.0",
        "100.127.255.255",
        "172.31.255.255",
        "192.0.0.9",
        "198.19.0.1",
        "127.0.0.1",
        "::",
        "::ffff:10.1.2.3",
        "64:ff9b::1",
        "100::1",
        "2001:1::1",
        "2002:1234::1",
        "3fff::1",
        "fe80::2",
        "ff02::1",
    ] {
        assert_eq!(
            name.check_answers(&[v6, address(ip), v4]),
            unavailable,
            "{ip}"
        );
    }
    let literal = SiteHost::parse("https://[2606:4700:4700::1111]/").unwrap();
    assert_eq!(literal.check_answers(&[v6]), Ok(()));
    assert_eq!(literal.check_answers(&[v4]), unavailable);
    assert_eq!(literal.check_answers(&[v6, v4]), unavailable);
    assert_eq!(
        SiteHost::parse("https://8.8.8.8"),
        Ok(SiteHost::Literal(v4))
    );
}
