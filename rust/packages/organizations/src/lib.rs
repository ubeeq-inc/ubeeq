//! Organization decisions over a trusted, single-tenant snapshot.
//!
//! These pure proposals do not authenticate callers or persist grants. The
//! host must reload and condition every input at commit, including absence
//! checks, the active owner set and the proof of recent authentication.
use serde_json::{Value, json};
use std::borrow::Cow;
pub use ubeeq_ecmascript_date::{LocalTime, Utc};

pub mod directory;
mod invitation;
pub use invitation::prepare_invitation_acceptance;

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: Cow<'static, str>,
}
impl Error {
    fn new(code: &'static str, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn scope(message: &'static str) -> Self {
        Self::new("scope_mismatch", message)
    }
    fn denied(message: &'static str) -> Self {
        Self::new("permission_denied", message)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

fn trim(text: &str) -> &str {
    // ECMAScript TrimString includes the BOM but excludes NEXT LINE.
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn identifier(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !trim(s).is_empty())
}
fn revision(v: &Value) -> Option<u64> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as u64)
}
fn membership(v: &Value) -> bool {
    ["id", "organizationId", "userId"]
        .iter()
        .all(|f| identifier(&v[*f]))
        && revision(&v["revision"]).is_some()
        && matches!(
            v["role"].as_str(),
            Some("owner" | "administrator" | "member" | "billing_manager")
        )
        && matches!(v["status"].as_str(), Some("active" | "suspended" | "ended"))
}
fn active(m: &Value) -> bool {
    m["status"] == "active" && membership(m)
}
fn workspace_role(v: &Value) -> bool {
    matches!(
        v.as_str(),
        Some("manager" | "publisher" | "editor" | "viewer")
    )
}
fn valid_grant(v: &Value) -> bool {
    ["id", "workspaceId", "membershipId"]
        .iter()
        .all(|f| identifier(&v[*f]))
        && revision(&v["revision"]).is_some()
        && workspace_role(&v["role"])
}

/// Create both records together. IDs, tenancy and the clock are host inputs.
pub fn prepare_organization_creation(input: &Value, clock: &impl LocalTime) -> Result<Value> {
    let name = trim(input["displayName"].as_str().unwrap_or_default());
    if name.is_empty()
        || ["organizationId", "membershipId", "creatorUserId"]
            .iter()
            .any(|k| input[*k].as_str().is_none_or(str::is_empty))
        || input["now"]
            .as_str()
            .and_then(|s| ubeeq_ecmascript_date::parse(s, clock))
            .is_none()
    {
        return Err(Error::scope(
            "Organization creation requires stable identifiers, a display name and timestamp.",
        ));
    }
    let mut result = json!({
       "organization":{"id":input["organizationId"],"displayName":name,"state":"active","revision":1,"createdAt":input["now"],"updatedAt":input["now"]},
       "ownerMembership":{"id":input["membershipId"],"organizationId":input["organizationId"],"userId":input["creatorUserId"],"role":"owner","status":"active","revision":1,"joinedAt":input["now"]}
    });
    if let Some(slug) = input.get("slug") {
        result["organization"]["slug"] = slug.clone();
    }
    Ok(result)
}

/// Missing ownership is never a personal grant. Reject both-owner rows too.
pub fn validate_workspace_ownership(ownership: &Value) -> Result<&Value> {
    let individual = ownership.get("personalOwnerUserId");
    let organization = ownership.get("ownerOrganizationId");
    if !identifier(&ownership["workspaceId"])
        || revision(&ownership["revision"]).is_none()
        || individual.is_some() == organization.is_some()
        || !individual.or(organization).is_some_and(identifier)
    {
        return Err(Error::scope(
            "A workspace must have exactly one valid administrative owner.",
        ));
    }
    Ok(ownership)
}

fn allowed(role: &Value, capability: &Value) -> bool {
    if !workspace_role(role) {
        return false;
    }
    match capability.as_str() {
        Some("read") => true,
        Some("edit" | "download_original") => role != "viewer",
        Some("publish") => role == "manager" || role == "publisher",
        Some(
            "manage_connections"
            | "manage_schedules"
            | "export"
            | "delete_content"
            | "assign_workspace_roles",
        ) => role == "manager",
        _ => false,
    }
}
fn grant_matches(g: &Value, owner: &Value, m: &Value) -> bool {
    valid_grant(g)
        && active(m)
        && m["role"] == "member"
        && owner["workspaceId"] == g["workspaceId"]
        && identifier(&owner["ownerOrganizationId"])
        && m["organizationId"] == owner["ownerOrganizationId"]
        && m["id"] == g["membershipId"]
}

/// Use the exact current organization, grant and membership for the actor.
/// Personal and administrative grants still require a known capability.
pub fn has_workspace_capability(input: &Value) -> Result<bool> {
    let owner = validate_workspace_ownership(&input["ownership"])?;
    let actor = &input["actorUserId"];
    let capability = &input["capability"];
    if !identifier(actor) || !allowed(&json!("manager"), capability) {
        return Ok(false);
    }
    if owner["personalOwnerUserId"] == *actor {
        return Ok(true);
    }
    let org = &input["organization"];
    let m = &input["membership"];
    if !identifier(&owner["ownerOrganizationId"])
        || org["id"] != owner["ownerOrganizationId"]
        || org["state"] != "active"
        || !active(m)
        || m["userId"] != *actor
        || m["organizationId"] != org["id"]
    {
        return Ok(false);
    }
    let grant = &input["grant"];
    Ok(
        matches!(m["role"].as_str(), Some("owner" | "administrator"))
            || (grant_matches(grant, owner, m) && allowed(&grant["role"], capability)),
    )
}

pub fn require_workspace_capability(input: &Value) -> Result<()> {
    if !has_workspace_capability(input)? {
        return Err(Error::new(
            "permission_denied",
            format!(
                "Workspace capability '{}' is required.",
                input["capability"].as_str().unwrap_or("undefined")
            ),
        ));
    }
    Ok(())
}

pub fn validate_workspace_grant<'a>(
    grant: &'a Value,
    ownership: &Value,
    member: &Value,
) -> Result<&'a Value> {
    validate_workspace_ownership(ownership)?;
    if !grant_matches(grant, ownership, member) {
        return Err(Error::scope(
            "Workspace grants require an active ordinary membership in the owning organization.",
        ));
    }
    Ok(grant)
}

/// The owner count must come from the same locked membership set as this edit.
pub fn validate_membership_change(input: &Value) -> Result<()> {
    let actor = &input["actor"];
    let current = &input["current"];
    let next = &input["next"];
    if !active(actor)
        || actor["organizationId"] != current["organizationId"]
        || ["id", "organizationId", "userId"]
            .iter()
            .any(|k| current[*k] != next[*k])
    {
        return Err(Error::scope(
            "Membership change is outside its organization scope.",
        ));
    }
    let invalid = || Error::scope("Invalid membership or owner count.");
    let owners = revision(&input["activeOwnerCount"]).ok_or_else(invalid)?;
    if !membership(current) || !membership(next) {
        return Err(invalid());
    }
    if !matches!(actor["role"].as_str(), Some("owner" | "administrator")) {
        return Err(Error::denied("Organization administration is required."));
    }
    if revision(&next["revision"]) != revision(&current["revision"]).map(|n| n + 1) {
        return Err(Error::new(
            "revision_conflict",
            "Membership revision is stale.",
        ));
    }
    if actor["role"] != "owner"
        && [current, next]
            .iter()
            .any(|m| matches!(m["role"].as_str(), Some("owner" | "administrator")))
    {
        return Err(Error::denied(
            "Only owners may change owners or administrators.",
        ));
    }
    if current["role"] == "owner"
        && current["status"] == "active"
        && (next["role"] != "owner" || next["status"] != "active")
        && owners == 1
    {
        return Err(Error::new(
            "last_owner_required",
            "At least one active organization owner is required.",
        ));
    }
    Ok(())
}

/// Validate an already accepted plan immediately before a conditional transfer.
pub fn validate_ownership_transfer_commit(input: &Value) -> Result<()> {
    let owner = validate_workspace_ownership(&input["ownership"])?;
    let plan = &input["plan"];
    let organization = &input["organization"];
    let member = &input["acceptingMembership"];
    if !identifier(&plan["id"])
        || !identifier(&plan["personalOwnerUserId"])
        || !workspace_role(&plan["postTransferRole"])
        || plan["state"] != "accepted"
        || input["recentAuthentication"] != true
        || input["dependenciesReady"] != true
        || organization["state"] != "active"
    {
        return Err(Error::new(
            "transfer_blocked",
            "Transfer is not accepted or its dependencies are not ready.",
        ));
    }
    if owner["workspaceId"] != plan["workspaceId"]
        || revision(&owner["revision"]) != revision(&plan["workspaceRevision"])
        || owner["personalOwnerUserId"] != plan["personalOwnerUserId"]
        || plan["initiatedByUserId"] != plan["personalOwnerUserId"]
        || organization["id"] != plan["receivingOrganizationId"]
        || revision(&organization["revision"]).is_none()
        || revision(&organization["revision"]) != revision(&plan["receivingOrganizationRevision"])
        || !active(member)
        || member["id"] != plan["acceptedByOwnerMembershipId"]
        || member["organizationId"] != organization["id"]
        || member["role"] != "owner"
    {
        return Err(Error::new(
            "revision_conflict",
            "Transfer authorities or revisions no longer match the accepted plan.",
        ));
    }
    Ok(())
}
