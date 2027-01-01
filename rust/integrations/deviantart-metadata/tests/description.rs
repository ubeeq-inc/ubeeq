use ubeeq_deviantart_metadata::description::{plain_text, title};

#[test]
fn title_normalizes_spacing_and_composition_without_folding_case() {
    assert_eq!(
        title("\u{feff} E\u{301}toile \u{a0}\t de\nmer "),
        "Étoile de mer"
    );
    assert_eq!(title("A\u{85}B"), "A\u{85}B");
    assert_ne!(title("Leaf"), title("leaf"));
}

#[test]
fn editor_blocks_and_explicit_blank_lines_are_equivalent() {
    for value in [
        "<p>x</p> <p>y</p>",
        "<p>x<br><br>y</p>",
        "x\r\n\r\ny",
        "<div>x</div>\n\t<div><strong>y</strong><br></div>",
        "<h6>x</h6> <blockquote>y</blockquote>",
    ] {
        assert_eq!(plain_text(value), Ok("x\n\ny".into()), "{value}");
    }
    assert_eq!(plain_text("first\nsecond"), Ok("first\nsecond".into()));
    assert_eq!(
        plain_text("<ul><li>A</li><li>B</li></ul>"),
        Ok("A\nB".into())
    );
    assert_eq!(plain_text("<pre>a \t b\nc</pre>"), Ok("a \t b\nc".into()));
    assert_eq!(
        plain_text("<p>cafe\u{301}&nbsp;&amp; tea</p>"),
        Ok("café & tea".into())
    );
}

#[test]
fn inert_content_cannot_change_line_breaks_or_expose_script_text() {
    assert_eq!(
        plain_text("a\nb<template><p>hidden</p></template>c"),
        Ok("a\nbc".into())
    );
    assert_eq!(
        plain_text(
            "a<style>private</style><script>private</script><iframe>private</iframe><object>private</object>b"
        ),
        Ok("ab".into())
    );
    assert_eq!(
        plain_text("<a href='javascript:void(0)'>visible</a>"),
        Ok("visible".into())
    );
    assert_eq!(plain_text("2 < 3 & 4 > 1"), Ok("2 < 3 & 4 > 1".into()));
}

#[test]
fn keep_real_link_targets_and_image_alt_without_echoing_authority() {
    for (html, expected) in [
        (
            "<a href='https://EXAMPLE.test:443/a?x=2&amp;y=3'>read</a>",
            "read (https://example.test/a?x=2&y=3)",
        ),
        (
            "<a href='https://example.test'>https://example.test/</a>",
            "https://example.test/",
        ),
        ("<a href='#more'>read</a>", "read (#more)"),
        (
            "<img src='https://example.test/one' alt='map'>",
            "map (https://example.test/one)",
        ),
        ("<img src='file:///hidden' alt='text only'>", "text only"),
        (
            "<a href='https://user:pass@example.test/'>shown</a>",
            "shown",
        ),
    ] {
        assert_eq!(plain_text(html), Ok(expected.into()), "{html}");
    }
}

#[test]
fn bound_description_length_and_walk_before_recursive_processing() {
    assert!(plain_text(&"🌿".repeat(524_289)).is_err());
    assert!(plain_text(&"<br>".repeat(50_001)).is_err());
    assert!(plain_text(&format!("{}X{}", "<div>".repeat(128), "</div>".repeat(128))).is_err());
    assert_eq!(
        plain_text(&format!("{}X{}", "<div>".repeat(127), "</div>".repeat(127))),
        Ok("X".into())
    );
}
