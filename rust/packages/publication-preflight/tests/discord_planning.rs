use ubeeq_publication_preflight::discord::planning::{
    Channel, Layout, Part, Problem, heading, pack,
};

const ROOM: &str = "400000000000000000";
const THREAD: &str = "500000000000000000";
const FIRST: &str = "600000000000000000";
const SECOND: &str = "600000000000000001";
const MIB: u64 = 1024 * 1024;
fn channel(kind: u8) -> Channel<'static> {
    Channel {
        id: ROOM,
        kind,
        can_create_thread: true,
        requires_tag: false,
        tags: None,
    }
}
#[test]
fn requested_thread_needs_explicit_valid_parent_and_layout() {
    let ch = channel(0);
    assert_eq!(
        ch.place(Layout::ExistingThread, Some(THREAD), [])
            .unwrap()
            .thread_id,
        Some(THREAD)
    );
    for thread in [Some(ROOM), Some("wrong"), None] {
        assert_eq!(
            ch.place(Layout::ExistingThread, thread, []),
            Err(Problem::InvalidThread)
        )
    }
    for l in [Layout::NewThread, Layout::Channel] {
        assert_eq!(ch.place(l, Some(THREAD), []), Err(Problem::InvalidThread))
    }
    let mut no_bot = channel(0);
    no_bot.can_create_thread = false;
    assert_eq!(
        no_bot.place(Layout::NewThread, None, []),
        Err(Problem::BotRequired)
    );
    assert_eq!(
        channel(5).place(Layout::NewThread, None, []),
        Err(Problem::InvalidLayout)
    );
    assert_eq!(
        channel(0).place(Layout::Forum, None, []),
        Err(Problem::InvalidLayout)
    );
    assert_eq!(
        channel(2).place(Layout::Channel, None, []),
        Err(Problem::InvalidChannel)
    );
}
#[test]
fn forum_tags_must_match_the_verified_selection() {
    let ch = Channel {
        requires_tag: true,
        tags: Some(&[FIRST, SECOND]),
        ..channel(15)
    };
    let placement = ch
        .place(Layout::Channel, None, [SECOND, FIRST, SECOND])
        .unwrap();
    assert_eq!(
        serde_json::to_value(placement).unwrap(),
        serde_json::json!({"layout":"forum","tags":[SECOND,FIRST]})
    );
    assert_eq!(ch.place(Layout::Forum, None, []), Err(Problem::InvalidTags));
    assert_eq!(
        ch.place(Layout::Forum, None, [THREAD]),
        Err(Problem::InvalidTags)
    );
    assert_eq!(
        ch.place(Layout::NewThread, None, []),
        Err(Problem::InvalidLayout)
    );
    assert_eq!(
        channel(0).place(Layout::Channel, None, [FIRST]),
        Err(Problem::InvalidTags)
    );
    let six: Vec<_> = (1..=6).map(|n| format!("70000000000000000{n}")).collect();
    assert_eq!(
        channel(15).place(Layout::Forum, None, six.iter().map(String::as_str)),
        Err(Problem::InvalidTags)
    );
}
#[test]
fn content_order_survives_multibyte_text_and_upload_boundaries() {
    let long = "🎨".repeat(1900) + "last";
    let items = [
        Part::File { value: 0, bytes: 7 },
        Part::Text(&long),
        Part::File {
            value: 1,
            bytes: 19 * MIB,
        },
        Part::File {
            value: 2,
            bytes: 5 * MIB,
        },
        Part::File { value: 3, bytes: 1 },
    ];
    let messages = pack("heading", items, 20 * MIB).unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0].files, [0]);
    assert_eq!(messages[1].text, "🎨".repeat(1900));
    assert!(messages[1].files.is_empty());
    assert_eq!(messages[2].text, "last");
    assert_eq!(messages[2].files, [1, 2]);
    assert_eq!(messages[3].text, "");
    assert_eq!(messages[3].files, [3]);
}
#[test]
fn reject_invalid_sizes_instead_of_losing_or_reordering_a_file() {
    for bytes in [0, 20 * MIB + 1, u64::MAX] {
        assert_eq!(
            pack("intro", [Part::File { bytes, value: 0 }], 20 * MIB),
            Err(Problem::FileSize)
        )
    }
    assert_eq!(
        pack(
            "",
            [Part::File {
                value: 1,
                bytes: 25 * MIB
            }],
            u64::MAX
        ),
        Err(Problem::FileSize)
    );
    for count in [1, 10, 11, 20, 21, 100, 2000] {
        let messages = pack(
            "",
            (0..count).map(|value| Part::File { value, bytes: 1 }),
            1,
        )
        .unwrap();
        assert!(messages.iter().all(|m| (1..=10).contains(&m.files.len())));
        assert!(messages.into_iter().flat_map(|m| m.files).eq(0..count));
    }
}
#[test]
fn empty_content_and_overflow_do_not_produce_partial_batches() {
    assert_eq!(pack::<()>("", [], 1), Err(Problem::Empty));
    assert_eq!(
        pack::<()>(&"a".repeat(1901), [], 1),
        Err(Problem::IntroductionTooLong)
    );
    assert_eq!(
        pack::<()>("title", (0..200).map(|_| Part::Text("body")), 1),
        Err(Problem::TooManyMessages)
    );
    assert_eq!(
        heading("Title\r\n*one* _two_ [x] | ~ \\"),
        r"**Title \*one\* \_two\_ \[x\] \| \~ \\**"
    );
}
