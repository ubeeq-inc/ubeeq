use ubeeq_membership_access::{
    Scope, Source,
    companion::{Campaign, Post, Previous, Work},
    reference::{Error, Field, Import, Strategy, available_slug},
};
const HOME: Scope<'static> = Scope {
    tenant: "tenant",
    cell: "cell",
    creator: "one",
};
const WORK: Work<'static> = Work {
    scope: HOME,
    id: "work",
    actor: "author",
    can_edit: true,
    deleted: false,
};
const SOURCE: Campaign<'static> = Campaign {
    source: Source {
        scope: HOME,
        id: "connection",
        owner: "author",
        usable: true,
    },
    id: "campaign",
    selectors: &[],
};
const POST: Post<'static> = Post {
    tenant: "tenant",
    cell: "cell",
    source: "connection",
    campaign: "campaign",
    previous_work: Some("work"),
};
const UNMAPPED: Post<'static> = Post {
    previous_work: None,
    ..POST
};

#[test]
fn mapping_checks_both_creators_and_rejects_an_ambiguous_absence() {
    let other = Work {
        scope: Scope {
            creator: "previous",
            ..HOME
        },
        id: "old",
        ..WORK
    };
    let post = Post {
        previous_work: Some("old"),
        ..POST
    };
    assert!(
        WORK.map_reference(&SOURCE, &post, Previous::Found(other))
            .is_ok()
    );
    assert!(
        WORK.map_reference(&SOURCE, &post, Previous::Missing("old"))
            .is_ok()
    );
    for bad in [
        Work {
            can_edit: false,
            ..other
        },
        Work {
            actor: "other",
            ..other
        },
        Work {
            scope: Scope {
                tenant: "another",
                ..HOME
            },
            ..other
        },
        Work {
            scope: Scope {
                cell: "another",
                ..HOME
            },
            ..other
        },
    ] {
        assert!(
            WORK.map_reference(&SOURCE, &post, Previous::Found(bad))
                .is_err()
        );
    }
    assert!(
        WORK.map_reference(&SOURCE, &POST, Previous::Missing("work"))
            .is_err()
    );
    assert!(
        WORK.map_reference(&SOURCE, &post, Previous::Unmapped)
            .is_err()
    );
}

#[test]
fn keep_local_only_acknowledges_while_selected_edits_advance_once() {
    for strategy in [Strategy::KeepLocal, Strategy::Selected(&[])] {
        let plan = WORK.resolve_reference(&SOURCE, &POST, 7, strategy).unwrap();
        assert_eq!(plan.next_revision, None);
        assert!(plan.accepted.is_empty());
    }
    let list = &[Field::Description, Field::Description];
    let plan = WORK
        .resolve_reference(&SOURCE, &POST, 7, Strategy::Selected(list))
        .unwrap();
    assert_eq!(plan.accepted, list);
    assert_eq!(plan.next_revision, Some(8));
    let all = WORK
        .resolve_reference(&SOURCE, &POST, 7, Strategy::AcceptRemote)
        .unwrap();
    assert_eq!(all.accepted, [Field::Title, Field::Description]);
    assert_eq!(
        WORK.resolve_reference(&SOURCE, &POST, u64::MAX, Strategy::AcceptRemote),
        Err(Error::Revision)
    );
}

#[test]
fn resolution_requires_current_editor_and_matching_reference() {
    for bad in [
        Work {
            can_edit: false,
            ..WORK
        },
        Work {
            deleted: true,
            ..WORK
        },
        Work {
            id: "different",
            ..WORK
        },
        Work {
            actor: "elsewhere",
            ..WORK
        },
    ] {
        assert_eq!(
            bad.resolve_reference(&SOURCE, &POST, 1, Strategy::KeepLocal),
            Err(Error::Reference)
        );
    }
    for post in [
        UNMAPPED,
        Post {
            source: "other",
            ..POST
        },
        Post {
            campaign: "other",
            ..POST
        },
        Post {
            cell: "other",
            ..POST
        },
    ] {
        assert!(
            WORK.resolve_reference(&SOURCE, &post, 1, Strategy::AcceptRemote)
                .is_err()
        );
    }
}

#[test]
fn import_preserves_an_existing_association_and_never_guesses_between_origins() {
    assert_eq!(
        POST.import(&SOURCE, "author", Previous::Found(WORK), []),
        Ok(Import::Mapped("work"))
    );
    assert_eq!(
        UNMAPPED.import(&SOURCE, "author", Previous::Unmapped, []),
        Ok(Import::Draft)
    );
    assert_eq!(
        UNMAPPED.import(&SOURCE, "author", Previous::Unmapped, [WORK]),
        Ok(Import::Associate("work"))
    );
    assert_eq!(
        UNMAPPED.import(
            &SOURCE,
            "author",
            Previous::Unmapped,
            [
                WORK,
                Work {
                    id: "extra",
                    ..WORK
                }
            ]
        ),
        Err(Error::Conflict)
    );
    assert_eq!(
        POST.import(&SOURCE, "author", Previous::Missing("work"), [WORK]),
        Err(Error::Conflict)
    );
    for bad in [
        Work {
            deleted: true,
            ..WORK
        },
        Work {
            can_edit: false,
            ..WORK
        },
        Work {
            scope: Scope {
                creator: "other",
                ..HOME
            },
            ..WORK
        },
    ] {
        assert_eq!(
            POST.import(&SOURCE, "author", Previous::Found(bad), []),
            Err(Error::Conflict)
        );
        assert_eq!(
            UNMAPPED.import(&SOURCE, "author", Previous::Unmapped, [bad]),
            Err(Error::Conflict)
        );
    }
    assert_eq!(
        UNMAPPED.import(&SOURCE, "other", Previous::Unmapped, []),
        Err(Error::Reference)
    );
    assert_eq!(
        UNMAPPED.import(
            &Campaign {
                source: Source {
                    usable: false,
                    ..SOURCE.source
                },
                ..SOURCE
            },
            "author",
            Previous::Unmapped,
            []
        ),
        Err(Error::Reference)
    );
}

#[test]
fn slug_reserves_all_older_names_even_after_a_rename() {
    assert_eq!(
        available_slug("  A...B! ", "post", ["a-b", "a-b-2", "a-b-4"]).as_deref(),
        Some("a-b-3")
    );
    assert_eq!(
        available_slug("  ア ", "post", ["post"]).as_deref(),
        Some("post-2")
    );
    assert_eq!(available_slug("", "../", []), None);
    assert_eq!(
        available_slug(&"x".repeat(150), "post", []),
        Some("x".repeat(120))
    );
}
