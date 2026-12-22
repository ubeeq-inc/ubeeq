//! Validate a pending invitation at use time. The host supplies the verified
//! address and token digest. Never accept a claimed identity from the command.
use super::*;
use std::collections::{HashMap, HashSet};

fn expired() -> Error {
    Error::new(
        "invitation_expired",
        "The invitation is expired or no longer pending.",
    )
}
fn unauthorized() -> Error {
    Error::denied("Invitation authority or recipient proof is no longer valid.")
}
fn conflict() -> Error {
    Error::scope("Invitation membership conflicts with current organization state.")
}

/// Return an atomic acceptance proposal. The invitation is a private storage
/// record, including its existing digest. A host must project a safe response.
pub fn prepare_invitation_acceptance(input: &Value, clock: &impl LocalTime) -> Result<Value> {
    let invitation = &input["invitation"];
    let org = &input["organization"];
    let inviter = &input["inviter"];
    let recipient = &input["recipient"];
    let role = &invitation["proposedRole"];
    let timestamp = |v: &Value| {
        v.as_str()
            .and_then(|s| ubeeq_ecmascript_date::parse(s, clock))
            .ok_or_else(expired)
    };
    if invitation["state"] != "pending"
        || timestamp(&invitation["expiresAt"])? <= timestamp(&input["now"])?
    {
        return Err(expired());
    }
    let version = revision(&invitation["revision"]).ok_or_else(unauthorized)?;
    if ![
        &invitation["id"],
        &invitation["organizationId"],
        &invitation["inviterMembershipId"],
        &invitation["tokenHash"],
        &invitation["normalizedRecipientAddress"],
        &recipient["userId"],
        &recipient["tokenHash"],
        &input["newMembershipId"],
    ]
    .into_iter()
    .all(identifier)
        || revision(&org["revision"]).is_none()
        || org["state"] != "active"
        || org["id"] != invitation["organizationId"]
        || !active(inviter)
        || inviter["id"] != invitation["inviterMembershipId"]
        || inviter["organizationId"] != org["id"]
        || !matches!(inviter["role"].as_str(), Some("owner" | "administrator"))
        || !matches!(
            role.as_str(),
            Some("administrator" | "member" | "billing_manager")
        )
        || (inviter["role"] == "administrator" && role == "administrator")
        || recipient["normalizedVerifiedAddress"] != invitation["normalizedRecipientAddress"]
        || recipient["tokenHash"] != invitation["tokenHash"]
    {
        return Err(unauthorized());
    }
    let (id, prior) = match input.get("existingMembership") {
        Some(old) => {
            if !membership(old)
                || old["organizationId"] != org["id"]
                || old["userId"] != recipient["userId"]
                || old["status"] != "ended"
            {
                return Err(conflict());
            }
            (&old["id"], revision(&old["revision"]).ok_or_else(conflict)?)
        }
        None => (&input["newMembershipId"], 0),
    };
    let member = json!({"id":id,"organizationId":org["id"],"userId":recipient["userId"],"role":role,
        "status":"active","revision":prior+1,"joinedAt":input["now"]});
    let owners: HashMap<_, _> = input["workspaceOwnership"]
        .as_array()
        .ok_or_else(conflict)?
        .iter()
        .filter_map(|v| Some((v["workspaceId"].as_str()?, v)))
        .collect();
    let proposed = invitation["proposedWorkspaceGrants"]
        .as_array()
        .ok_or_else(conflict)?;
    let mut seen = HashSet::new();
    for g in proposed {
        if !seen.insert(g["workspaceId"].as_str()) {
            return Err(Error::scope(
                "An invitation cannot contain duplicate workspace grants.",
            ));
        }
    }
    let invitation_id = invitation["id"].as_str().ok_or_else(unauthorized)?;
    let mut grants = Vec::with_capacity(proposed.len());
    for (index, g) in proposed.iter().enumerate() {
        let grant = json!({"id":format!("{invitation_id}:{index}"),"workspaceId":g["workspaceId"],
            "membershipId":id,"role":g["role"],"revision":1});
        let owner = g["workspaceId"]
            .as_str()
            .and_then(|key| owners.get(key))
            .copied()
            .unwrap_or(&Value::Null);
        validate_workspace_grant(&grant, owner, &member)?;
        grants.push(grant);
    }
    let mut accepted = invitation.clone();
    accepted["state"] = json!("accepted");
    accepted["revision"] = json!(version + 1);
    Ok(json!({"membership":member,"grants":grants,"invitation":accepted}))
}
