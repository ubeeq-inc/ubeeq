use ubeeq_reviewed_batches::{Error, Layout, Scope, Snapshot};
fn home() -> Scope<'static> {
    Scope {
        tenant: "tenant",
        cell: "west",
        creator: "creator",
        actor: "user",
    }
}
fn target(id: &str) -> Snapshot<'_> {
    Snapshot {
        id,
        revision: 1,
        updated_at: "2026-01-01T00:00:00.000Z",
        archived_at: None,
    }
}
fn layout() -> Layout {
    Layout::new(10_000, 200, 50).unwrap()
}

#[test]
fn reviewed_evidence_matches_all_fields() {
    let row = target("one");
    assert!(row.matches(&row));
    for change in [
        target("two"),
        Snapshot { revision: 2, ..row },
        Snapshot {
            updated_at: "tomorrow",
            ..row
        },
        Snapshot {
            archived_at: Some("yesterday"),
            ..row
        },
    ] {
        assert!(!row.matches(&change));
    }
    assert!(!target("").matches(&target("")));
}

#[test]
fn confirmation_cannot_cross_scope_or_outlive_review() {
    let layout = layout();
    let stored = layout
        .prepare(home(), "r", "remove", 100, 1, &[target("one")])
        .unwrap();
    for scope in [
        Scope {
            tenant: "other",
            ..home()
        },
        Scope {
            cell: "other",
            ..home()
        },
        Scope {
            creator: "other",
            ..home()
        },
        Scope {
            actor: "other",
            ..home()
        },
        Scope {
            actor: " ",
            ..home()
        },
    ] {
        assert_eq!(
            layout.window(stored, scope, "r", 10, 0),
            Err(Error::WrongScope)
        );
    }
    assert_eq!(
        layout.window(stored, home(), "other", 10, 0),
        Err(Error::WrongScope)
    );
    assert_eq!(
        layout.window(stored, home(), "r", 100, 0),
        Err(Error::Expired)
    );
    assert_eq!(
        layout.window(stored, home(), "r", 101, 0),
        Err(Error::Expired)
    );
    for offset in [1, 50, usize::MAX] {
        assert_eq!(
            layout.window(stored, home(), "r", 10, offset),
            Err(Error::InvalidOffset)
        );
    }
    for broken in [
        ubeeq_reviewed_batches::Review {
            eligible: 2,
            ..stored
        },
        ubeeq_reviewed_batches::Review {
            chunks: 2,
            ..stored
        },
        ubeeq_reviewed_batches::Review {
            selected: 10_001,
            ..stored
        },
        ubeeq_reviewed_batches::Review {
            command: "",
            ..stored
        },
    ] {
        assert_eq!(
            layout.window(broken, home(), "r", 10, 0),
            Err(Error::InvalidReview)
        );
    }
}
#[test]
fn refuse_incomplete_or_substituted_evidence() {
    let layout = layout();
    let rows = [target("one"), target("two")];
    let stored = layout
        .prepare(home(), "r", "remove", 100, 4, &rows)
        .unwrap();
    let win = layout.window(stored, home(), "r", 10, 0).unwrap();
    let mut replaced = stored;
    replaced.command = "restore";
    assert_eq!(win.targets(replaced, 0, &rows), Err(Error::WrongChunk));
    assert_eq!(win.targets(stored, 1, &rows), Err(Error::WrongChunk));
    assert_eq!(win.targets(stored, 0, &rows[..1]), Err(Error::WrongChunk));
    assert_eq!(
        win.targets(stored, 0, &[target("one"); 2]),
        Err(Error::DuplicateTarget)
    );
    assert_eq!(
        win.targets(stored, 0, &[target("one"), target("bad\n")]),
        Err(Error::InvalidTarget)
    );
    assert_eq!(win.targets(stored, 0, &rows), Ok(&rows[..]));
}
#[test]
fn preview_counts_exclusions_and_rejects_duplicates_across_chunks() {
    for (chunk, step) in [(0, 0), (0, 1), (20, 0), (10, 11), (20, 12)] {
        assert_eq!(Layout::new(20, chunk, step), Err(Error::InvalidLayout));
    }
    let layout = Layout::new(10, 2, 1).unwrap();
    let preview = |n, rows: &[Snapshot]| layout.prepare(home(), "r", "archive", 100, n, rows);
    let empty = preview(10, &[]).unwrap();
    assert_eq!(empty.chunks, 0);
    assert_eq!(
        layout.window(empty, home(), "r", 20, 0),
        Err(Error::InvalidOffset)
    );
    assert_eq!(preview(11, &[]), Err(Error::InvalidReview));
    assert_eq!(preview(0, &[target("x")]), Err(Error::InvalidReview));
    assert_eq!(
        preview(3, &[target("x"), target("y"), target("x")]),
        Err(Error::DuplicateTarget)
    );
    assert_eq!(preview(1, &[target("")]), Err(Error::InvalidTarget));
    assert_eq!(
        preview(
            1,
            &[Snapshot {
                archived_at: Some(""),
                ..target("x")
            }]
        ),
        Err(Error::InvalidTarget)
    );
}
#[test]
fn any_last_page_length_visits_each_selected_item_in_order() {
    let ids: Vec<_> = (0..10_000).map(|i| i.to_string()).collect();
    let targets: Vec<_> = ids.iter().map(|id| target(id)).collect();
    let layout = layout();
    for n in (1..=450).chain([9_999, 10_000]) {
        let selected = &targets[..n];
        let r = layout
            .prepare(home(), "r", "archive", 100, n, selected)
            .unwrap();
        let mut offset = Some(0);
        let mut all = Vec::new();
        while let Some(pos) = offset {
            let w = layout.window(r, home(), "r", 99, pos).unwrap();
            let index = w.chunk_index();
            let chunk = selected.chunks(200).nth(index).unwrap();
            let page = w.targets(r, index, chunk).unwrap();
            assert!(!page.is_empty() && page.len() <= 50);
            all.extend_from_slice(page);
            offset = w.next_offset();
            assert_eq!(offset, (all.len() < n).then_some(all.len()));
        }
        assert_eq!(all, selected);
    }
}
#[test]
fn large_counts_cannot_wrap_the_last_page() {
    let layout = Layout::new(usize::MAX, 2, 1).unwrap();
    let r = ubeeq_reviewed_batches::Review {
        scope: home(),
        id: "review",
        command: "apply",
        expires_at_ms: 20,
        selected: usize::MAX,
        eligible: usize::MAX,
        chunks: usize::MAX.div_ceil(2),
    };
    let w = layout
        .window(r, home(), "review", 5, usize::MAX - 1)
        .unwrap();
    assert_eq!(w.next_offset(), None);
    assert_eq!(
        w.targets(r, w.chunk_index(), &[target("last")])
            .unwrap()
            .len(),
        1
    );
}
