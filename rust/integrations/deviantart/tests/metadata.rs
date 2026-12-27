use serde_json::json;
use ubeeq_deviantart::metadata::*;

#[test]
fn title_and_paragraphs_have_stable_unicode_and_boundaries() {
    assert_eq!(title("\u{feff}Cafe\u{301} \r\n  title  "), "Café title");
    assert_eq!(
        description("A & B\n\nC\nD").unwrap(),
        "<p>A &amp; B<br><br>C<br>D</p>"
    );
    assert_eq!(
        description("a\n<b>b\nc</b>").unwrap(),
        "<p>a<br><strong>b<br>c</strong></p>"
    );
    assert_eq!(
        description("<div><p>one</p>\n<p>two<br></p></div>").unwrap(),
        "<p>one<br><br>two</p>"
    );
    assert_eq!(
        description("<h5>head</h5>\n<pre>    line\nnext</pre>").unwrap(),
        "<h3>head</h3><pre>    line\nnext</pre>"
    );
}

#[test]
fn strips_active_markup_credentials_and_unapproved_links() {
    let input = r#"<div><script>bad()</script><iframe>frame</iframe><object>bad</object><template>secret</template><a href="javascript:bad()">no</a><a href="https://name:pass@example.test/">label</a><img src="data:text/plain,hi" alt=" &amp; safe" onerror="bad()"><i id="a">ok</i></div>"#;
    assert_eq!(
        description(input).unwrap(),
        "<p>nolabel &amp; safe<em>ok</em></p>"
    );
    assert_eq!(
        description("<a href='https://EXAMPLE.test?a=1&amp;b=2'>go</a>").unwrap(),
        r#"<p><a href="https://example.test/?a=1&amp;b=2">go</a></p>"#
    );
}

#[test]
fn comments_keep_links_and_escape_literal_markup() {
    let raw = "<p>Hello &lt;world&gt;</p><p><a href='https://example.test'>label</a></p><ul><li>x</li><li>y</li></ul>";
    assert_eq!(
        plain_text(raw).unwrap(),
        "Hello <world>\n\nlabel (https://example.test/)\n\nx\ny"
    );
    assert_eq!(
        submission("<p>one &lt;x&gt; &amp; two</p>").unwrap(),
        "one &lt;x&gt; &amp; two"
    );
    assert_eq!(plain_html("a\nb").unwrap(), "<p>a<br>b</p>");
    assert_eq!(
        plain_text("<img src='https://example.test/i' alt='tree'>").unwrap(),
        "tree (https://example.test/i)"
    );
}

#[test]
fn project_work_body_or_use_fallback_description() {
    let mut work = json!({"title":"Hello","description":"saved","body":[
        {"type":"heading","level":5,"text":"1 < 2"},{"type":"quote","quote":"words"},
        {"type":"divider"},{"type":"embed","url":"https://example.test","label":"link"},
        {"type":"embed","url":"javascript:bad()"}]});
    assert_eq!(
        project(&work).unwrap().description,
        r#"<h3>1 &lt; 2</h3><blockquote>words</blockquote><hr><p><a href="https://example.test/">link</a></p>"#
    );
    work["body"][0]["type"] = json!("unknown");
    assert_eq!(project(&work).unwrap().description, "<p>saved</p>");
}

#[test]
fn descriptions_have_input_and_structure_budgets() {
    assert_eq!(description(&"🌊".repeat(524289)), Err(Error::InputBudget));
    assert_eq!(
        description(&"<div>".repeat(129)),
        Err(Error::StructureBudget)
    );
    assert_eq!(
        description(&"<br>".repeat(50_001)),
        Err(Error::StructureBudget)
    );
}
