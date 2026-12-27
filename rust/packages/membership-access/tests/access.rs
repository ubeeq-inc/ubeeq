use ubeeq_membership_access::{
    Assignment, Decision, Evidence, Grant, Group, Mapping, Scope, Source, Viewer, matches_selection,
};

const SELF: Scope<'static> = Scope {
    tenant: "tenant",
    cell: "home",
    creator: "creator",
};
const VIEWER: Viewer<'static> = Viewer {
    scope: SELF,
    account: Some("member"),
    linked: Some("member"),
};
const GROUP: Group<'static> = Group {
    scope: SELF,
    id: "group",
    owner: "owner",
    active: true,
};

fn bound(expires_at: i64) -> Evidence<'static, i64> {
    Evidence {
        source: Source {
            scope: SELF,
            id: "campaign",
            owner: "owner",
            usable: true,
        },
        mapping: Mapping {
            scope: SELF,
            id: "rule",
            owner: "owner",
            source: "campaign",
            group: "group",
            version: 2,
            held: false,
            active: true,
        },
        grant: Grant {
            scope: SELF,
            account: "member",
            group: "group",
            source: "campaign",
            mapping: "rule",
            version: 2,
            active: true,
            expires_at,
        },
    }
}
fn assignment(group: Group<'static>, public: bool) -> Assignment<'static, i64> {
    Assignment {
        group,
        public_previews: public,
        evidence: vec![bound(17), bound(23), bound(12)],
    }
}

#[test]
fn selector_identity_and_holds() {
    assert!(matches_selection(true, false, &[], &["one"]));
    assert!(matches_selection(true, false, &["one", "two"], &["two"]));
    assert!(!matches_selection(true, false, &["one"], &["One"]));
    assert!(!matches_selection(true, true, &[], &["one"]));
    assert!(!matches_selection(false, false, &[], &["one"]));
}

#[test]
fn longest_valid_grant_wins_only_until_expiry() {
    for now in [0, 12, 17, 22] {
        assert_eq!(
            VIEWER.decide(false, now, [assignment(GROUP, true)]),
            Decision::Active(23)
        );
    }
    for now in [23, 24] {
        assert_eq!(
            VIEWER.decide(false, now, [assignment(GROUP, true)]),
            Decision::EntitlementRequired
        );
    }
    let mut a = assignment(GROUP, false);
    a.evidence[1].mapping.held = true;
    assert_eq!(VIEWER.decide(false, 10, [a]), Decision::Active(17));
}

#[test]
fn public_preview_is_explicit_and_scoped() {
    let anonymous = Viewer {
        scope: SELF,
        account: None,
        linked: None,
    };
    assert_eq!(
        anonymous.decide(true, 10, [assignment(GROUP, true)]),
        Decision::PublicPreview
    );
    assert_eq!(
        anonymous.decide(false, 10, [assignment(GROUP, true)]),
        Decision::AuthenticationRequired
    );
    assert_eq!(
        anonymous.decide(true, 10, [assignment(GROUP, false)]),
        Decision::AuthenticationRequired
    );
    for group in [
        Group {
            active: false,
            ..GROUP
        },
        Group { id: "", ..GROUP },
        Group {
            scope: Scope {
                creator: "another",
                ..SELF
            },
            ..GROUP
        },
    ] {
        assert_eq!(
            anonymous.decide(true, 10, [assignment(group, true)]),
            Decision::AuthenticationRequired
        );
        assert_eq!(
            VIEWER.decide(true, 10, [assignment(group, true)]),
            Decision::EntitlementRequired
        );
    }
}

#[test]
fn crossing_any_scope_boundary_invalidates_the_grant() {
    for other in [
        Scope {
            tenant: "other",
            ..SELF
        },
        Scope {
            creator: "other",
            ..SELF
        },
        Scope {
            cell: "other",
            ..SELF
        },
        Scope { cell: "", ..SELF },
    ] {
        assert_eq!(
            Viewer {
                scope: other,
                ..VIEWER
            }
            .expiry(GROUP, &bound(9), 1),
            None
        );
        assert_eq!(
            VIEWER.expiry(
                Group {
                    scope: other,
                    ..GROUP
                },
                &bound(9),
                1
            ),
            None
        );
        for pos in 0..3 {
            let mut e = bound(9);
            match pos {
                0 => e.source.scope = other,
                1 => e.mapping.scope = other,
                _ => e.grant.scope = other,
            }
            assert_eq!(VIEWER.expiry(GROUP, &e, 1), None);
        }
    }
}
#[test]
fn every_grant_binding_is_required() {
    for linked in [None, Some("other")] {
        assert_eq!(
            Viewer { linked, ..VIEWER }.expiry(GROUP, &bound(9), 1),
            None
        );
    }
    type Change = fn(&mut Evidence<'static, i64>);
    let cases: [Change; 17] = [
        |e| e.grant.account = "other",
        |e| e.grant.source = "other",
        |e| e.grant.active = false,
        |e| e.grant.group = "other",
        |e| e.grant.mapping = "other",
        |e| e.grant.version = 1,
        |e| e.source.owner = "other",
        |e| e.source.usable = false,
        |e| e.mapping.owner = "other",
        |e| e.mapping.held = true,
        |e| e.mapping.group = "other",
        |e| e.mapping.source = "other",
        |e| e.mapping.active = false,
        |e| {
            e.mapping.version = 0;
            e.grant.version = 0
        },
        |e| {
            e.mapping.id = "";
            e.grant.mapping = ""
        },
        |e| e.grant.expires_at = 1,
        |e| e.source.id = "other",
    ];
    for change in cases {
        let mut e = bound(9);
        change(&mut e);
        assert_eq!(VIEWER.expiry(GROUP, &e, 1), None)
    }
}
