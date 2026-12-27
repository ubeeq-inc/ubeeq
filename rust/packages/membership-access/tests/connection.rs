use ubeeq_membership_access::{
    Group, Scope,
    connection::{Campaign, Connection, Dependent, Error, Owned},
    maintenance::Partition,
};
const HOME: Partition<'static> = Partition {
    tenant: "tenant",
    cell: "cell",
};
const LINK: Connection<'static> = Connection {
    partition: HOME,
    id: "site",
    owner: "owner",
};
const FIRST: Campaign<'static> = Campaign {
    partition: HOME,
    id: "first",
    connection: "site",
};
const OTHER: Campaign<'static> = Campaign {
    partition: HOME,
    id: "other",
    connection: "two",
};
const GROUP: Group<'static> = Group {
    scope: Scope {
        tenant: "tenant",
        cell: "cell",
        creator: "book",
    },
    id: "read",
    owner: "owner",
    active: true,
};

fn account() -> Owned<'static> {
    LINK.owned(
        HOME,
        "owner",
        [
            FIRST,
            OTHER,
            Campaign {
                id: "second",
                ..FIRST
            },
        ],
    )
    .unwrap()
}
#[test]
fn account_and_campaigns_are_bound_to_the_current_partition() {
    for home in [
        Partition {
            cell: "different",
            ..HOME
        },
        Partition {
            tenant: "different",
            ..HOME
        },
    ] {
        assert!(matches!(
            LINK.owned(home, "owner", [FIRST]),
            Err(Error::Scope)
        ));
        assert!(matches!(
            LINK.owned(
                HOME,
                "owner",
                [Campaign {
                    partition: home,
                    ..FIRST
                }]
            ),
            Err(Error::Scope)
        ));
        let row = Dependent::Grant {
            key: "grant",
            campaign: "first",
            active: true,
        };
        assert_eq!(account().disconnect([(home, row)]), Err(Error::Scope));
    }
    assert!(matches!(
        LINK.owned(HOME, "stranger", [FIRST]),
        Err(Error::Owner)
    ));
    assert!(matches!(
        LINK.owned(
            HOME,
            "owner",
            [
                FIRST,
                Campaign {
                    connection: "two",
                    ..FIRST
                }
            ]
        ),
        Err(Error::Ambiguous)
    ));
}

#[test]
fn selection_preserves_requested_order_with_only_recognized_capabilities() {
    let link = account();
    let allowed = ["post", "tier", "sync"];
    assert_eq!(
        link.selection(
            &["tier", "charge", "post", "tier"],
            &allowed,
            &["second", "first", "second"]
        ),
        Ok((vec!["tier", "post", "tier"], vec!["second", "first"]))
    );
    assert_eq!(link.selection(&[], &allowed, &[]), Ok((vec![], vec![])));
    for id in ["other", "missing", ""] {
        assert_eq!(
            link.selection(&["post"], &allowed, &["first", id]),
            Err(Error::Campaign)
        );
    }
}

fn mapping(
    id: &'static str,
    campaign: &'static str,
    group: Option<Group<'static>>,
) -> Dependent<'static> {
    Dependent::Mapping {
        id,
        campaign,
        owner: "owner",
        group_id: "read",
        group,
        active: true,
    }
}

#[test]
fn disconnect_keeps_foreign_authorizations_and_fences_submitted_attempts() {
    let attempt = |key, owner, connection, submitted, fenced| Dependent::Attempt {
        key,
        connection,
        owner,
        submitted,
        fenced,
    };
    let grant = |key, campaign, active| Dependent::Grant {
        key,
        campaign,
        active,
    };
    let rows = [
        mapping("mapped", "first", Some(GROUP)),
        mapping("another", "second", Some(GROUP)),
        mapping("unrelated", "other", None),
        grant("active", "first", true),
        grant("inactive", "first", false),
        grant("foreign", "other", true),
        attempt("pending", "owner", "site", false, false),
        attempt("issued", "owner", "site", true, false),
        attempt("fenced", "owner", "site", true, true),
        attempt("other", "foreign", "site", false, false),
        attempt("new", "owner", "another", false, false),
    ];
    let plan = account().disconnect(rows.map(|r| (HOME, r))).unwrap();
    assert_eq!(plan.connection, "site");
    assert_eq!(plan.campaigns, ["first", "second"]);
    assert_eq!(plan.mappings, ["mapped", "another"]);
    assert_eq!(plan.affected_creators, ["book"]);
    assert_eq!(plan.grants, ["active"]);
    assert_eq!(plan.cancel_attempts, ["pending"]);
    assert_eq!(plan.fence_exchanges, ["issued"]);
}

#[test]
fn a_foreign_or_unresolved_active_group_blocks_the_entire_command() {
    for bad in [
        None,
        Some(Group {
            id: "other",
            ..GROUP
        }),
        Some(Group {
            owner: "foreign",
            ..GROUP
        }),
        Some(Group {
            scope: Scope {
                cell: "other",
                ..GROUP.scope
            },
            ..GROUP
        }),
    ] {
        assert_eq!(
            account().disconnect([(HOME, mapping("id", "first", bad))]),
            Err(Error::Group)
        );
    }
    assert_eq!(
        account().disconnect([
            (HOME, mapping("id", "first", Some(GROUP))),
            (HOME, mapping("id", "second", Some(GROUP)))
        ]),
        Err(Error::Ambiguous)
    );
}
