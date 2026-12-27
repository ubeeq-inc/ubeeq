use ubeeq_membership_access::maintenance::{Change, Error, Partition, Record, plan};
const HOME: Partition<'static> = Partition {
    tenant: "tenant",
    cell: "home",
};
type Entry = Record<'static, i64>;

fn grant(
    id: &'static str,
    account: &'static str,
    active: bool,
    expires: i64,
    recheck: Option<i64>,
) -> Entry {
    Record::Grant {
        id,
        account,
        active,
        expires,
        recheck,
    }
}
fn link(account: &'static str, linked: bool, verified: bool) -> Entry {
    Record::Link {
        account,
        linked,
        verified,
    }
}

#[test]
fn deadline_overrides_recheck_and_closed_grants_do_nothing() {
    for active in [true, false] {
        for expires in [9, 10, 11] {
            for recheck in [None, Some(9), Some(10), Some(11)] {
                let out = plan(
                    HOME,
                    10,
                    [(HOME, grant("id", "reader", active, expires, recheck))],
                )
                .unwrap();
                let expired = active && expires <= 10;
                let due = active && expires > 10 && matches!(recheck, Some(9 | 10));
                assert_eq!(out.changes.len(), usize::from(expired));
                if expired {
                    assert_eq!(
                        out.changes,
                        [Change::ExpireGrant {
                            id: "id",
                            account: "reader"
                        }]
                    );
                }
                assert_eq!(out.due_accounts.len(), usize::from(due));
                if due {
                    assert_eq!(out.due_accounts, ["reader"]);
                }
            }
        }
    }
}

#[test]
fn rechecks_preserve_first_seen_order_across_several_grants_and_links() {
    let entries = [
        link("new", true, false),
        link("verified", true, true),
        link("old", false, false),
        grant("one", "two", true, 11, Some(7)),
        grant("two", "one", true, 11, Some(8)),
        link("two", true, false),
        grant("three", "two", true, 20, Some(3)),
        grant("four", "one", true, 9, None),
    ];
    let p = plan(HOME, 10, entries.map(|r| (HOME, r))).unwrap();
    assert_eq!(p.partition, HOME);
    assert_eq!(p.due_accounts, ["two", "one", "new"]);
    assert_eq!(
        p.changes,
        [Change::ExpireGrant {
            id: "four",
            account: "one"
        }]
    );
}

#[test]
fn remove_only_unused_attempts_and_finished_deliveries_after_retention() {
    for now in [8, 9, 10] {
        let records = [
            Record::Attempt {
                key: "same",
                expires: 9,
                submitted: false,
            },
            Record::Delivery {
                key: "same",
                expires: 9,
                finished: true,
            },
            Record::Attempt {
                key: "uncertain",
                expires: 7,
                submitted: true,
            },
            Record::Delivery {
                key: "pending",
                expires: 7,
                finished: false,
            },
        ];
        let p = plan(HOME, now, records.map(|r| (HOME, r))).unwrap();
        if now < 9 {
            assert!(p.changes.is_empty())
        } else {
            assert_eq!(
                p.changes,
                [
                    Change::RemoveAttempt("same"),
                    Change::RemoveDelivery("same")
                ]
            );
        }
        assert!(p.due_accounts.is_empty());
    }
}

#[test]
fn invalid_or_ambiguous_inventory_never_returns_partial_effects() {
    let first = (HOME, grant("id", "reader", true, 1, None));
    for foreign in [
        Partition {
            cell: "elsewhere",
            ..HOME
        },
        Partition {
            tenant: "elsewhere",
            ..HOME
        },
    ] {
        assert_eq!(
            plan(HOME, 10, [first, (foreign, link("reader", true, false))]),
            Err(Error::Partition)
        );
    }
    assert_eq!(
        plan(Partition { tenant: "", ..HOME }, 10, []),
        Err(Error::Partition)
    );
    for malformed in [
        link("", false, true),
        grant("other", " ", false, 0, None),
        Record::Attempt {
            key: " id",
            expires: 1,
            submitted: false,
        },
    ] {
        assert_eq!(
            plan(HOME, 10, [first, (HOME, malformed)]),
            Err(Error::Identity)
        );
    }
    for duplicate in [
        first.1,
        link("reader", false, true),
        Record::Attempt {
            key: "same",
            expires: 11,
            submitted: true,
        },
        Record::Delivery {
            key: "same",
            expires: 11,
            finished: true,
        },
    ] {
        assert_eq!(
            plan(HOME, 10, [(HOME, duplicate); 2]),
            Err(Error::Duplicate)
        );
    }
    assert_eq!(
        plan(
            HOME,
            10,
            [first, (HOME, grant("id", "other", true, 11, None))]
        ),
        Err(Error::Duplicate)
    );
}
