use serde_json::json;
use ubeeq_profile_content::*;

#[test]
fn slug_limits_apply_after_normalization_and_history_is_stable() {
    let policy = SlugPolicy::new(Some(4), "untitled").unwrap();
    assert_eq!(policy.normalize("  --Foo  Bar---"), "foo-");
    assert_eq!(policy.normalize("雪"), "untitled");
    assert_eq!(policy.normalize("K"), "k");
    assert_eq!(
        normalize_slug_history(["", "Foo", "Foo", "FOO", "bar", "雪"], |v| policy
            .normalize(v)),
        ["foo", "bar", "untitled"]
    );
    assert!(matches_content_slug("new", [" Before "], "before", |v| {
        policy.normalize(v)
    }));
    assert!(!matches_content_slug("Old", [], "Old", |v| policy.normalize(v)));
    assert_eq!(
        SlugPolicy::new(Some(0), "ok").unwrap_err(),
        SlugError::InvalidLimit
    );
    for value in ["", "A", "a--b", "bad-", "-bad", "a.b"] {
        assert_eq!(
            SlugPolicy::new(None, value).unwrap_err(),
            SlugError::InvalidFallback
        );
    }
}

#[test]
fn links_enforce_label_bindings_and_reject_credentials() {
    let policy = ProfileLinkPolicy {
        allow_custom: true,
        domains_by_label: &[("Example", &["Example.ORG"])],
        max_links: None,
    };
    let values = json!([
        {"label":" example ", "url":"https://X.example.org:443/test a"},
        {"label":"Example", "url":"https://notexample.org"},
        {"label":"Example", "url":"https://example.org.other.test"},
        {"label":"Example", "url":"https://user@example.org"},
        {"label":"Custom", "url":"https://example.test"},
        {"label":"Custom", "url":"javascript:void(0)"},
        {"label":"Custom", "url":"//example.test/path"},
        {"url":"http://[::1]"}
    ]);
    let result = normalize_profile_external_links(&values, policy);
    assert_eq!(
        json!(result),
        json!([
            {"label":"Example","url":"https://x.example.org/test%20a"},
            {"label":"Custom","url":"https://example.test/"},
            {"label":"[::1]","url":"http://[::1]/"}
        ])
    );
    assert_eq!(
        normalize_profile_external_links(
            &values,
            ProfileLinkPolicy {
                allow_custom: false,
                ..policy
            }
        )
        .len(),
        1
    );
}

#[test]
fn rejected_links_consume_slots_before_filtering() {
    let policy = ProfileLinkPolicy {
        allow_custom: true,
        domains_by_label: &[],
        max_links: Some(1),
    };
    let items = json!([null, {"url":"https://example.org/"}]);
    assert!(normalize_profile_external_links(&items, policy).is_empty());
    let full = json!(vec![json!({"url":"https://example.org"}); 20]);
    assert_eq!(
        normalize_profile_external_links(
            &full,
            ProfileLinkPolicy {
                max_links: None,
                ..policy
            }
        )
        .len(),
        12
    );
}

#[test]
fn formatting_drops_attributes_and_escapes_markup_like_the_core() {
    let input = "<p><b>bold</b><br/><LI>item</li></p><br><i>x</i></p>";
    assert_eq!(
        sanitize_limited_rich_text(input, 100).as_deref(),
        Some("<strong>bold</strong><br>item<br><br><em>x</em>")
    );
    let input = r#"<b class="x">title</b><img src="x">&lt;script&gt;&quot;&amp;#39;"#;
    assert_eq!(
        sanitize_limited_rich_text(input, 80).as_deref(),
        Some("title</strong>&lt;script&gt;&quot;&#039;")
    );
    assert_eq!(
        limited_rich_text_to_plain_text("a<BR />b &amp; &lt;tag&gt;"),
        "a\nb & <tag>"
    );
    assert_eq!(sanitize_limited_rich_text(" \u{feff}\t", 10), None);
    assert_eq!(
        sanitize_limited_rich_text("a<broken", 12).as_deref(),
        Some("a&lt;broken")
    );
}

#[test]
fn text_limits_count_utf16_units_after_entity_decoding() {
    for (n, text) in [(1, "&amp;"), (2, "&amp;�"), (3, "&amp;🌊"), (4, "&amp;🌊a")] {
        assert_eq!(
            sanitize_limited_rich_text("&amp;🌊a", n).as_deref(),
            Some(text)
        );
    }
    assert_eq!(
        sanitize_limited_rich_text("<b>abc</b>", 0).as_deref(),
        Some("<strong></strong>")
    );
    assert_eq!(trim("\u{feff}\u{85}\u{feff}"), "\u{85}");
}
