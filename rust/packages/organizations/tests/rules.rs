use serde_json::{Value, json};
use ubeeq_organizations::*;
fn created() -> Value {
    prepare_organization_creation(
        &json!({
           "organizationId":"press","membershipId":"owner","creatorUserId":"founder",
           "displayName":"\u{feff} New Press \t","now":"2026-01-01T00:00:00Z"
        }),
        &Utc,
    )
    .unwrap()
}
fn member() -> Value {
    json!({"id":"m","userId":"u","organizationId":"press","role":"member","status":"active","revision":1})
}
fn workspace() -> Value {
    json!({"workspaceId":"w","ownerOrganizationId":"press","revision":1})
}
#[test]
fn one_creation_proposes_both_rows() {
    let records = created();
    assert_eq!(records["organization"]["displayName"], "New Press");
    assert!(records["organization"].get("slug").is_none());
    assert_eq!(
        records["organization"]["id"],
        records["ownerMembership"]["organizationId"]
    );
    assert_eq!(records["ownerMembership"]["role"], "owner");
    assert_eq!(records["ownerMembership"]["status"], "active");
    assert_eq!(
        records["organization"]["createdAt"],
        records["ownerMembership"]["joinedAt"]
    );
}
#[test]
fn grant_is_bound_to_an_active_member_and_workspace() {
    let mut req = json!({"actorUserId":"u","organization":created()["organization"],"ownership":workspace(),"membership":member(),
        "grant":{"id":"g","workspaceId":"w","membershipId":"m","role":"publisher","revision":1},"capability":"publish"});
    assert!(has_workspace_capability(&req).unwrap());
    req["capability"] = json!("delete_content");
    assert_eq!(
        require_workspace_capability(&req).unwrap_err().code,
        "permission_denied"
    );
    req["capability"] = json!("read");
    for (field, key, value) in [
        ("membership", "status", "suspended"),
        ("grant", "workspaceId", "other"),
        ("organization", "state", "closed"),
        ("membership", "role", "billing_manager"),
        ("membership", "userId", "other"),
        ("grant", "membershipId", "other"),
    ] {
        let mut changed = req.clone();
        changed[field][key] = json!(value);
        assert!(!has_workspace_capability(&changed).unwrap());
    }
    for v in [
        json!(0),
        json!(1.5),
        json!(true),
        json!(9007199254740992_u64),
    ] {
        req["grant"]["revision"] = v;
        assert!(!has_workspace_capability(&req).unwrap());
    }
}
fn invitation() -> Value {
    let values = created();
    json!({"now":"2026-01-01T00:00:00Z","inviter":values["ownerMembership"],"organization":values["organization"],
        "recipient":{"userId":"u","normalizedVerifiedAddress":"user@example.test","tokenHash":"fixture"},
        "invitation":{"id":"i","state":"pending","expiresAt":"2026-01-01T00:00:00.001Z","normalizedRecipientAddress":"user@example.test",
          "proposedRole":"member","inviterMembershipId":"owner","organizationId":"press","revision":3,"tokenHash":"fixture",
          "proposedWorkspaceGrants":[{"workspaceId":"w","role":"editor"}],"retained":true},
        "newMembershipId":"new","workspaceOwnership":[workspace()]})
}
#[test]
fn rejoin_reuses_an_ended_membership_and_preserves_private_attributes() {
    let mut req = invitation();
    req["existingMembership"] = member();
    assert_eq!(
        prepare_invitation_acceptance(&req, &Utc).unwrap_err().code,
        "scope_mismatch"
    );
    req["existingMembership"]["status"] = json!("ended");
    let proposal = prepare_invitation_acceptance(&req, &Utc).unwrap();
    assert_eq!(proposal["membership"]["id"], "m");
    assert_eq!(proposal["membership"]["revision"], 2);
    assert_eq!(
        proposal["grants"],
        json!([{"id":"i:0","workspaceId":"w","membershipId":"m","role":"editor","revision":1}])
    );
    assert_eq!(proposal["invitation"]["revision"], 4);
    assert_eq!(proposal["invitation"]["state"], "accepted");
    assert_eq!(proposal["invitation"]["retained"], true);
    assert_eq!(req["invitation"]["state"], "pending");
}
#[test]
fn acceptance_checks_time_proof_and_role_before_issuing_grants() {
    let mut req = invitation();
    req["now"] = json!("2025-12-31T19:00:00.001-05:00");
    assert_eq!(
        prepare_invitation_acceptance(&req, &Utc).unwrap_err().code,
        "invitation_expired"
    );
    for (field, key, value) in [
        ("inviter", "role", "member"),
        ("recipient", "tokenHash", "other"),
        (
            "recipient",
            "normalizedVerifiedAddress",
            "other@example.test",
        ),
        ("invitation", "proposedRole", "owner"),
    ] {
        let mut req = invitation();
        req[field][key] = json!(value);
        assert_eq!(
            prepare_invitation_acceptance(&req, &Utc).unwrap_err().code,
            "permission_denied"
        );
    }
    let mut req = invitation();
    req["invitation"]["proposedWorkspaceGrants"][0]["workspaceId"] = json!("foreign");
    assert_eq!(
        prepare_invitation_acceptance(&req, &Utc).unwrap_err().code,
        "scope_mismatch"
    );
}
#[test]
fn owner_count_and_membership_revision_must_be_current() {
    let owner = created()["ownerMembership"].clone();
    let mut req = json!({"actor":owner,"current":owner,"next":owner,"activeOwnerCount":1});
    req["next"]["status"] = json!("suspended");
    assert_eq!(
        validate_membership_change(&req).unwrap_err().code,
        "revision_conflict"
    );
    req["next"]["revision"] = json!(2);
    assert_eq!(
        validate_membership_change(&req).unwrap_err().code,
        "last_owner_required"
    );
    req["activeOwnerCount"] = json!(2);
    assert!(validate_membership_change(&req).is_ok());
    req["actor"]["role"] = json!("administrator");
    assert_eq!(
        validate_membership_change(&req).unwrap_err().code,
        "permission_denied"
    );
}
#[test]
fn transfer_needs_current_authorities_on_both_sides() {
    let data = created();
    let mut req = json!({"ownership":{"workspaceId":"w","personalOwnerUserId":"u","revision":6},
       "organization":data["organization"],"acceptingMembership":data["ownerMembership"],
       "dependenciesReady":true,"recentAuthentication":true,"plan":{"id":"plan","workspaceId":"w","workspaceRevision":6,
       "personalOwnerUserId":"u","receivingOrganizationId":"press","receivingOrganizationRevision":1,"initiatedByUserId":"u",
       "acceptedByOwnerMembershipId":"owner","postTransferRole":"manager","state":"accepted"}});
    validate_ownership_transfer_commit(&req).unwrap();
    req["recentAuthentication"] = json!("yes");
    assert_eq!(
        validate_ownership_transfer_commit(&req).unwrap_err().code,
        "transfer_blocked"
    );
    req["recentAuthentication"] = json!(true);
    req["organization"]["revision"] = json!(2);
    assert_eq!(
        validate_ownership_transfer_commit(&req).unwrap_err().code,
        "revision_conflict"
    );
    req["ownership"]["ownerOrganizationId"] = json!("press");
    assert_eq!(
        validate_ownership_transfer_commit(&req).unwrap_err().code,
        "scope_mismatch"
    );
}
