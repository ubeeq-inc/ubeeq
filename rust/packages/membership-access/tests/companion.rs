use ubeeq_membership_access::{
    Scope, Source,
    companion::{Campaign, Error, Hosted, Post, Previous, Publication, Task, Work},
};

const PLACE: Scope<'static> = Scope {
    tenant: "tenant",
    cell: "home",
    creator: "creator",
};
const WORK: Work<'static> = Work {
    scope: PLACE,
    id: "work",
    actor: "author",
    can_edit: true,
    deleted: false,
};
const LIVE: Publication<'static> = Publication {
    scope: PLACE,
    work: "work",
    hosted: Hosted::Live(Some("https://site.example/work")),
};
const CAMPAIGN: Campaign<'static> = Campaign {
    source: Source {
        scope: PLACE,
        id: "connection",
        owner: "author",
        usable: true,
    },
    id: "campaign",
    selectors: &["tier", "benefit"],
};
const TASK: Task<'static> = Task {
    scope: PLACE,
    owner: "author",
    work: "work",
    campaign: "campaign",
};
const POST: Post<'static> = Post {
    tenant: "tenant",
    cell: "home",
    source: "connection",
    campaign: "campaign",
    previous_work: None,
};

#[test]
fn scheduled_content_can_be_configured_but_only_live_content_can_be_handed_off() {
    let scheduled = Publication {
        hosted: Hosted::Scheduled,
        ..LIVE
    };
    assert_eq!(WORK.eligible(&[]), Ok(false));
    assert_eq!(WORK.eligible(std::slice::from_ref(&scheduled)), Ok(true));
    assert_eq!(
        WORK.prepare(&CAMPAIGN, &[scheduled], &[]),
        Err(Error::Publication)
    );
    assert_eq!(
        WORK.prepare(
            &CAMPAIGN,
            &[
                Publication {
                    hosted: Hosted::Live(None),
                    ..LIVE
                },
                LIVE
            ],
            &[]
        ),
        Err(Error::Publication)
    );
    assert_eq!(
        WORK.prepare(&CAMPAIGN, &[LIVE], &["benefit", "tier", "tier"]),
        Ok("https://site.example/work")
    );
    assert_eq!(
        WORK.prepare(&CAMPAIGN, &[LIVE], &["other"]),
        Err(Error::Selector)
    );
    let deleted = Work {
        deleted: true,
        ..WORK
    };
    assert_eq!(deleted.eligible(&[LIVE]), Ok(false));
    assert_eq!(deleted.prepare(&CAMPAIGN, &[LIVE], &[]), Err(Error::Work));
    assert_eq!(
        deleted.map(&CAMPAIGN, &TASK, &POST, Previous::Unmapped),
        Err(Error::Work)
    );
}

#[test]
fn all_records_belong_to_the_same_author_and_home() {
    for scope in [
        Scope {
            tenant: "other",
            ..PLACE
        },
        Scope {
            cell: "other",
            ..PLACE
        },
        Scope {
            creator: "other",
            ..PLACE
        },
    ] {
        assert_eq!(WORK.eligible(&[Publication { scope, ..LIVE }]), Ok(false));
        assert!(!WORK.visible(&Task { scope, ..TASK }));
        let other = Campaign {
            source: Source {
                scope,
                ..CAMPAIGN.source
            },
            ..CAMPAIGN
        };
        assert_eq!(WORK.prepare(&other, &[LIVE], &[]), Err(Error::Campaign));
        assert_eq!(
            WORK.map(&other, &TASK, &POST, Previous::Unmapped),
            Err(Error::Reference)
        );
    }
    for work in [
        Work {
            can_edit: false,
            ..WORK
        },
        Work { actor: "", ..WORK },
    ] {
        assert_eq!(work.eligible(&[LIVE]), Err(Error::Work));
        assert!(!work.visible(&TASK));
        assert_eq!(work.prepare(&CAMPAIGN, &[LIVE], &[]), Err(Error::Work));
    }
    for source in [
        Source {
            usable: false,
            ..CAMPAIGN.source
        },
        Source {
            owner: "other",
            ..CAMPAIGN.source
        },
    ] {
        assert_eq!(
            WORK.prepare(&Campaign { source, ..CAMPAIGN }, &[LIVE], &[]),
            Err(Error::Campaign)
        );
    }
    for task in [
        Task {
            owner: "other",
            ..TASK
        },
        Task {
            work: "other",
            ..TASK
        },
    ] {
        assert!(!WORK.visible(&task));
        assert_eq!(
            WORK.map(&CAMPAIGN, &task, &POST, Previous::Unmapped),
            Err(Error::Reference)
        );
    }
    assert!(WORK.visible(&TASK));
    assert_eq!(
        WORK.eligible(&[Publication {
            work: "other",
            ..LIVE
        }]),
        Ok(false)
    );
}

#[test]
fn matching_is_local_to_a_campaign_and_its_connection() {
    let map = |post: &Post<'_>| WORK.map(&CAMPAIGN, &TASK, post, Previous::Unmapped);
    assert_eq!(map(&POST), Ok(()));
    for post in [
        Post {
            tenant: "other",
            ..POST
        },
        Post {
            cell: "other",
            ..POST
        },
        Post {
            source: "other",
            ..POST
        },
        Post {
            campaign: "other",
            ..POST
        },
    ] {
        assert_eq!(map(&post), Err(Error::Reference));
    }
    assert_eq!(
        WORK.map(
            &CAMPAIGN,
            &Task {
                campaign: "other",
                ..TASK
            },
            &POST,
            Previous::Unmapped
        ),
        Err(Error::Reference)
    );
}

#[test]
fn moving_a_post_requires_current_access_to_both_works() {
    let linked = Post {
        previous_work: Some("old"),
        ..POST
    };
    let old = Work {
        scope: Scope {
            creator: "second",
            ..PLACE
        },
        id: "old",
        ..WORK
    };
    let map = |previous| WORK.map(&CAMPAIGN, &TASK, &linked, previous);
    assert_eq!(map(Previous::Found(old)), Ok(()));
    assert_eq!(map(Previous::Missing("old")), Ok(()));
    assert_eq!(map(Previous::Missing("other")), Err(Error::PreviousWork));
    assert_eq!(map(Previous::Unmapped), Err(Error::PreviousWork));
    for invalid in [
        Work {
            actor: "other",
            ..old
        },
        Work {
            can_edit: false,
            ..old
        },
        Work {
            scope: Scope {
                cell: "other",
                ..PLACE
            },
            ..old
        },
        WORK,
    ] {
        assert_eq!(map(Previous::Found(invalid)), Err(Error::PreviousWork));
    }
    let same = Post {
        previous_work: Some(WORK.id),
        ..POST
    };
    assert_eq!(
        WORK.map(&CAMPAIGN, &TASK, &same, Previous::Missing(WORK.id)),
        Err(Error::PreviousWork)
    );
    assert_eq!(
        WORK.map(&CAMPAIGN, &TASK, &same, Previous::Found(WORK)),
        Ok(())
    );
}
