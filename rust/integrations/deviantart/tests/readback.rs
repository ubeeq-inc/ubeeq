use serde_json::{Value, json};
use ubeeq_deviantart::readback::{Error, deviation, draft, read_description};

const UUID: &str = "2644fde6-145c-4a5d-8612-f736a83894c4";
const ID: &str = "stash:42";

fn entity() -> Value {
    json!({"@@entities":{
        "deviation":{"other":{"stashPrivateid":1,"title":"Ignore"},"ours":{"title":"Title","isPublished":false,"stashPrivateid":42,"author":8,
            "isAiGenerated":false,"isAiUseDisallowed":true}},
        "deviationExtended":{"ours":{"deviationUuid":UUID,"descriptionText":{"html":{"markup":"<p>Don't run scripts</p>","type":"html"}}}},
        "user":{"8":{"uuid":"remote","username":"editor","extra":"private"}}
    }})
}
fn page(data: &Value) -> String {
    format!(
        "window.__INITIAL_STATE__ = JSON.parse({});",
        json!(data.to_string())
    )
}
fn tiptap(nodes: Value) -> String {
    json!({"version":1,"document":{"type":"doc","content":nodes}}).to_string()
}

#[test]
fn draft_requires_matching_private_item_and_known_state() {
    let data = entity();
    let html = page(&data)
        .replace("Don't", r"Don\'t")
        .replace("scripts", r"\x73cripts");
    let result = draft(ID, &html).unwrap();
    assert_eq!(result.remote_id, ID);
    assert_eq!(result.title, "Title");
    assert_eq!(
        result.description.as_deref(),
        Some("<p>Don't run scripts</p>")
    );
    assert_eq!(result.tags.len(), 0);
    assert_eq!(
        result.metadata,
        json!({"author":{"userid":"remote","username":"editor"},"is_ai_generated":false,
        "noai":true,"stash_itemid":"42","stash_deviationid":UUID,"stash_tags_known":false})
    );
    assert_eq!(draft("stash:41", &html).err(), Some(Error::Identity));
    assert!(draft("stash:", &html).is_err());
    let mut changed = data.clone();
    changed["@@entities"]["deviation"]["other"]["stashPrivateid"] = json!("42");
    assert_eq!(draft(ID, &page(&changed)).err(), Some(Error::Identity));
    for flag in [json!(true), json!("false"), Value::Null] {
        let mut changed = data.clone();
        changed["@@entities"]["deviation"]["ours"]["isPublished"] = flag;
        assert_eq!(draft(ID, &page(&changed)).err(), Some(Error::NotDraft));
    }
    let mut missing = data;
    missing["@@entities"]["deviationExtended"]["ours"]["descriptionText"] = Value::Null;
    assert!(draft(ID, &page(&missing)).is_err());
}

#[test]
fn unknown_tags_need_a_separate_exact_read() {
    let mut result = draft(ID, &page(&entity())).unwrap();
    assert_eq!(result.missing_tags_id(), Ok(Some(UUID)));
    let before = result.metadata.clone();
    let valid = json!({"deviationid":UUID.to_uppercase(),"tags":[{"name":"one"},{"tag_name":"two"},"three"]});
    for rows in [
        vec![],
        vec![json!({"id":"other","tags":[]})],
        vec![json!({"id":UUID})],
        vec![json!({"id":UUID,"tags":["ok",{}]})],
        vec![valid.clone(), valid.clone()],
    ] {
        assert!(result.supply_tags(&rows).is_err());
        assert_eq!(result.metadata, before);
    }
    result
        .supply_tags(&[json!({"id":"other","tags":["foreign"]}), valid])
        .unwrap();
    assert_eq!(result.tags, ["one", "two", "three"]);
    assert_eq!(result.missing_tags_id(), Ok(None));
    assert!(result.supply_tags(&[json!({"id":UUID,"tags":[]})]).is_err());
    let mut state = entity();
    state["@@entities"]["deviationExtended"]["ours"]["tags"] = json!([]);
    state["@@entities"]["deviation"]["ours"]["tags"] = json!(["old"]);
    let empty = draft(ID, &page(&state)).unwrap();
    assert_eq!(empty.missing_tags_id(), Ok(None));
    assert!(empty.tags.is_empty());
    state["@@entities"]["deviation"]["ours"]["tags"] = Value::Null;
    state["@@entities"]["deviationExtended"]["ours"]["tags"] = Value::Null;
    state["@@entities"]["deviationExtended"]["ours"]["deviationUuid"] = json!("invalid");
    assert_eq!(
        draft(ID, &page(&state)).unwrap().missing_tags_id(),
        Err(Error::UnknownTags)
    );
}

#[test]
fn broken_tag_entries_do_not_become_confirmed_absences() {
    for tags in [
        json!(["ok", {}]),
        json!([null]),
        json!([{"name":"   "}]),
        json!("wrong"),
    ] {
        let mut data = entity();
        data["@@entities"]["deviationExtended"]["ours"]["tags"] = tags.clone();
        assert_eq!(draft(ID, &page(&data)).err(), Some(Error::UnknownTags));
        assert_eq!(
            deviation(UUID, json!({"deviationid":UUID,"tags":tags})).err(),
            Some(Error::UnknownTags)
        );
    }
}

#[test]
fn decode_declared_documents_without_flattening_unsupported_nodes() {
    let body = tiptap(json!([
        {"type":"heading","attrs":{"level":4},"content":[{"type":"text","text":"A & B"}]},
        {"type":"paragraph","content":[
            {"type":"text","text":"<one>","marks":[{"type":"bold"},{"type":"italic"},{"type":"link","attrs":{"href":"https://example.invalid?a=1&b=2"}}]},
            {"type":"hardBreak"},{"type":"text","text":"two","marks":[{"type":"link","attrs":{"href":"javascript:alert(1)"}}]}]},
        {"type":"horizontalRule"},{"type":"codeBlock","content":[{"type":"text","text":"\"x\""}]}
    ]));
    let expected = "<h4>A &amp; B</h4><p><a href=\"https://example.invalid/?a=1&amp;b=2\"><em><strong>&lt;one&gt;</strong></em></a><br>two</p><hr><pre><code>&quot;x&quot;</code></pre>";
    assert_eq!(read_description(&body, Some("tiptap")).unwrap(), expected);
    let mut data = entity();
    data["@@entities"]["deviationExtended"]["ours"]["descriptionText"]["html"] =
        json!({"type":"tiptap","markup":body});
    assert_eq!(
        draft(ID, &page(&data)).unwrap().description.as_deref(),
        Some(expected)
    );
    assert_eq!(read_description(&body, None), Err(Error::UnsupportedFormat));
    for node in [
        json!({"type":"image"}),
        json!({"type":"doc"}),
        json!({"type":"hardBreak","content":[{}]}),
        json!({"type":"text","text":"x","marks":[{"type":"other"}]}),
        json!({"type":"paragraph","marks":[]}),
        json!({"type":"heading","attrs":{"level":7}}),
    ] {
        assert_eq!(
            read_description(&tiptap(json!([node])), Some("tiptap")),
            Err(Error::UnsupportedFormat)
        );
    }
    assert!(read_description("unknown", Some("other")).is_err());
    assert_eq!(
        read_description(" <p>x</p> ", Some("legacy")).unwrap(),
        " <p>x</p> "
    );
}

#[test]
fn scripts_are_never_evaluated_and_input_and_output_are_bounded() {
    for html in [
        "none",
        r#"window.__INITIAL_STATE__ = JSON.parse(run())"#,
        r#"window.__INITIAL_STATE__=JSON.parse("\xzz")"#,
        r#"window.__INITIAL_STATE__=JSON.parse("unclosed"#,
    ] {
        assert_eq!(draft(ID, html).err(), Some(Error::InvalidData));
    }
    assert_eq!(draft(ID, &"a".repeat(2_000_001)).err(), Some(Error::Budget));
    assert_eq!(
        read_description(&"a".repeat(1_048_577), None),
        Err(Error::Budget)
    );
    let many = tiptap(json!(vec![json!({"type":"hardBreak"}); 50_000]));
    assert_eq!(read_description(&many, Some("tiptap")), Err(Error::Budget));
    let encoded = tiptap(json!([{"type":"text","text":"&".repeat(450_000)}]));
    assert_eq!(
        read_description(&encoded, Some("tiptap")),
        Err(Error::Budget)
    );
}

#[test]
fn published_metadata_preserves_the_exact_identity_and_gallery_evidence() {
    let summary = json!({"deviationid":UUID.to_uppercase(),"title":"  Post  ","tags":["one",{"tag_name":"two"},{"name":"three"}],
        "text_content":{"body":{"html":" <p>About</p> "}},"gallery_folders":[{"name":"Featured"}]});
    let result = deviation(UUID, summary.clone()).unwrap();
    assert_eq!(result.remote_id, UUID);
    assert_eq!(result.title, "Post");
    assert_eq!(result.description.as_deref(), Some("<p>About</p>"));
    assert_eq!(result.tags, ["one", "two", "three"]);
    assert_eq!(result.metadata["feature"], true);
    assert_eq!(result.metadata["galleryMembershipKnown"], true);
    let empty = deviation(UUID, json!({"deviationid":UUID})).unwrap();
    assert_eq!(empty.metadata["galleryMembershipKnown"], false);
    assert_eq!(empty.title, "Untitled DeviantArt work");
    assert!(empty.metadata.get("feature").is_none());
    assert_eq!(deviation("other", summary).err(), Some(Error::Identity));
    assert_eq!(
        deviation(UUID, json!({"deviationid":"foreign"})).err(),
        Some(Error::Identity)
    );
}
