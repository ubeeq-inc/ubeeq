use serde_json::{Value, json};
use ubeeq_organizations::directory::*;

const T: &str = "2026-01-01T00:00:00Z";
const END: &str = "2026-01-08T00:00:00Z";
const ADDRESS: &str = "recipient@example.test";
const LIMITS: Limits = Limits {
    per_user: 2,
    members: 4,
    pending: 2,
};
fn owner() -> (Value, Vec<Value>) {
    let c = create("org", "first", "issuer", "Workspace", T, 0, LIMITS).unwrap();
    (c.organization.unwrap(), vec![c.membership.unwrap()])
}
fn fixed(digest: &str) -> Issue<'_> {
    Issue {
        digest,
        expires_at: END,
    }
}
fn recipient() -> Recipient<'static> {
    Recipient {
        user_id: "guest",
        verified_address: Some(ADDRESS),
    }
}
fn accept(digest: &str) -> Acceptance<'_> {
    Acceptance {
        recipient: recipient(),
        digest,
        new_membership_id: "incoming",
        active_inviter_user: "issuer",
        current_memberships: 0,
    }
}
fn request<'a>(id: &'a str, role: &'a str) -> NewInvitation<'a> {
    NewInvitation {
        id,
        address: ADDRESS,
        role,
        issue: fixed("fixture-secret-digest"),
        pending: 0,
    }
}
fn invite(directory: &Directory<'_>) -> Invitation {
    let created = directory
        .invite("issuer", request("invitation", "member"), T)
        .unwrap();
    assert_eq!(created.action, "invitation.created");
    assert!(
        !created
            .response
            .to_string()
            .contains("fixture-secret-digest")
    );
    created.invitation.unwrap()
}
fn joined(actor: &str, role: &str) -> Value {
    json!({"organizationId":"org","id":format!("m-{actor}"),"role":role,"status":"active","userId":actor,"revision":1,"joinedAt":T})
}

#[test]
fn account_join_excludes_ended_records_and_rejects_mixed_scope() {
    let (org, mut members) = owner();
    assert_eq!(
        list("issuer", [(&org, &members[0])], LIMITS).unwrap().len(),
        1
    );
    assert_eq!(
        list("foreign", [(&org, &members[0])], LIMITS).unwrap_err(),
        Rejection::Inconsistent
    );
    members[0]["status"] = json!("ended");
    assert!(
        list("issuer", [(&org, &members[0])], LIMITS)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        Directory::load(&org, &members, LIMITS),
        Err(Rejection::Inconsistent)
    ));
    assert!(matches!(
        create("a", "b", "c", "new", T, 2, LIMITS),
        Err(Rejection::MembershipLimit)
    ));
}
#[test]
fn directory_rejects_foreign_rows_and_scopes_the_membership_view() {
    let (org, mut members) = owner();
    members.extend([
        joined("guest", "member"),
        joined("billing", "billing_manager"),
    ]);
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    assert_eq!(
        d.state("issuer").unwrap()["members"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(d.state("guest").unwrap()["members"], json!([members[1]]));
    assert_eq!(d.state("billing").unwrap()["members"], json!([members[2]]));
    assert_eq!(d.state("other").unwrap_err(), Rejection::Denied);
    assert_eq!(
        d.invitations("guest", &[], T).unwrap_err(),
        Rejection::Denied
    );
    members[1]["organizationId"] = json!("foreign");
    assert!(matches!(
        Directory::load(&org, &members, LIMITS),
        Err(Rejection::Inconsistent)
    ));
    members[1] = members[0].clone();
    assert!(Directory::load(&org, &members, LIMITS).is_err());
}
#[test]
fn invitation_renewal_invalidates_old_token_and_rechecks_issuer() {
    let (org, mut members) = owner();
    members.push(joined("operator", "administrator"));
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    let first = invite(&d);
    assert!(matches!(
        d.invite("operator", request("id", "administrator"), T),
        Err(Rejection::Denied)
    ));
    assert!(matches!(
        d.invite(
            "issuer",
            NewInvitation {
                pending: 2,
                ..request("id", "member")
            },
            T
        ),
        Err(Rejection::InvitationLimit)
    ));
    assert!(matches!(
        d.resend("issuer", &first, &json!(2), fixed("next"), T),
        Err(Rejection::Stale)
    ));
    let renewed = d
        .resend("operator", &first, &json!(1), fixed("next"), T)
        .unwrap();
    assert_eq!(renewed.action, "invitation.resent");
    let row = renewed.invitation.unwrap();
    assert!(matches!(
        d.accept(accept("next"), &row, T),
        Err(Rejection::Denied)
    ));
    let proof = |digest| Acceptance {
        active_inviter_user: "operator",
        ..accept(digest)
    };
    assert!(matches!(
        d.accept(proof("fixture-secret-digest"), &row, T),
        Err(Rejection::Denied)
    ));
    let result = d.accept(proof("next"), &row, T).unwrap();
    assert_eq!(result.action, "invitation.accepted");
    assert_eq!(result.response["membership"]["id"], "incoming");
    assert!(result.response["invitation"].get("tokenHash").is_none());
    assert!(matches!(
        d.accept(proof("next"), &result.invitation.unwrap(), T),
        Err(Rejection::Domain(_))
    ));
    members[1]["revision"] = json!(2);
    let updated = Directory::load(&org, &members, LIMITS).unwrap();
    assert!(matches!(
        updated.accept(proof("next"), &row, T),
        Err(Rejection::Denied)
    ));
}
#[test]
fn verify_recipient_redact_invitation_and_distinguish_decline_from_revocation() {
    let (org, members) = owner();
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    let mut row = invite(&d);
    row.record["privateNotes"] = json!("hidden");
    assert_eq!(
        d.recipient_view(
            &Recipient {
                verified_address: None,
                ..recipient()
            },
            &row,
            T
        )
        .unwrap_err(),
        Rejection::VerifyAddress
    );
    assert_eq!(
        d.recipient_view(
            &Recipient {
                verified_address: Some("other@example.test"),
                ..recipient()
            },
            &row,
            T
        )
        .unwrap_err(),
        Rejection::WrongRecipient
    );
    assert_eq!(
        d.recipient_view(&recipient(), &row, END).unwrap()["state"],
        "expired"
    );
    assert!(matches!(
        d.decline(&recipient(), &row, "fixture-secret-digest", END),
        Err(Rejection::ClosedInvitation)
    ));
    assert!(
        d.invitations("issuer", std::slice::from_ref(&row), END)
            .unwrap()
            .is_empty()
    );
    let visible = d
        .invitations("issuer", std::slice::from_ref(&row), T)
        .unwrap();
    assert!(visible[0].get("privateNotes").is_none());
    assert!(visible[0].get("tokenHash").is_none());
    let revoked = d.revoke("issuer", &row, &json!(1)).unwrap();
    assert_eq!(
        d.recipient_view(&recipient(), &revoked.invitation.unwrap(), T)
            .unwrap()["state"],
        "revoked"
    );
    let declined = d
        .decline(&recipient(), &row, "fixture-secret-digest", T)
        .unwrap();
    assert_eq!(declined.action, "invitation.declined");
    let closed = declined.invitation.unwrap();
    assert_eq!(closed.record["state"], "revoked");
    assert_eq!(
        d.recipient_view(&recipient(), &closed, T).unwrap()["state"],
        "declined"
    );
    assert!(matches!(
        d.revoke("issuer", &closed, &json!(2)),
        Err(Rejection::Stale)
    ));
}
#[test]
fn ending_a_membership_requires_a_new_invitation_to_rejoin() {
    let (org, mut members) = owner();
    members.push(joined("guest", "member"));
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    let edit = |role: &str, status: &str, revision: u64| json!({"role":role,"status":status,"revision":revision});
    assert!(matches!(
        d.change_member("issuer", "m-guest", &edit("owner", "active", 1), T),
        Err(Rejection::ExplicitAcceptanceRequired)
    ));
    assert!(
        matches!(d.change_member("issuer","first",&edit("owner","ended",1),T),Err(Rejection::Domain(e)) if e.code=="last_owner_required")
    );
    let end = d
        .change_member("issuer", "m-guest", &edit("member", "ended", 1), T)
        .unwrap();
    members[1] = end.membership.unwrap();
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    assert!(matches!(
        d.change_member("issuer", "m-guest", &edit("member", "active", 2), T),
        Err(Rejection::ExplicitAcceptanceRequired)
    ));
    assert!(matches!(
        d.accept(
            Acceptance {
                current_memberships: 2,
                ..accept("fixture-secret-digest")
            },
            &invite(&d),
            T
        ),
        Err(Rejection::MembershipLimit)
    ));
    let rejoin = d
        .accept(accept("fixture-secret-digest"), &invite(&d), T)
        .unwrap();
    assert_eq!(rejoin.response["membership"]["revision"], 3);
    assert_eq!(rejoin.response["membership"]["id"], "m-guest");
    assert!(rejoin.response["membership"].get("endedAt").is_none());
}

#[test]
fn unsafe_revisions_and_non_directory_grants_never_change_membership() {
    let (org, mut members) = owner();
    members[0]["revision"] = json!(9_007_199_254_740_991_u64);
    let d = Directory::load(&org, &members, LIMITS).unwrap();
    let body = json!({"status":"active","role":"owner","revision":members[0]["revision"]});
    assert!(matches!(
        d.change_member("issuer", "first", &body, T),
        Err(Rejection::Inconsistent)
    ));
    let mut row = invite(&d);
    row.record["proposedWorkspaceGrants"] = json!([{"workspaceId": "private"}]);
    assert!(matches!(
        d.accept(accept("fixture-secret-digest"), &row, T),
        Err(Rejection::Inconsistent)
    ));
    assert!(matches!(
        d.resend("issuer", &row, &json!(1), fixed("different"), T),
        Err(Rejection::Inconsistent)
    ));
    row.record["proposedWorkspaceGrants"] = json!([]);
    row.record["organizationId"] = json!("another");
    assert!(matches!(
        d.recipient_view(&recipient(), &row, T),
        Err(Rejection::Denied)
    ));
}
