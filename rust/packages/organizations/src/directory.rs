//! Complete organization-scoped decisions, independent of storage or mail.
//!
//! Supply records from one trusted snapshot and commit the whole proposal
//! under the same authority and inventory conditions. Never return a stored
//! invitation or log a recipient proof.
use super::{active, identifier, membership, revision};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

mod invitations;
mod recipient;
pub use invitations::{Invitation, Issue, NewInvitation};
pub use recipient::{Acceptance, Recipient};

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    Denied,
    Stale,
    InvalidField,
    InvalidRole,
    MembershipLimit,
    InvitationLimit,
    VerifyAddress,
    WrongRecipient,
    ClosedInvitation,
    ExplicitAcceptanceRequired,
    Inconsistent,
    Domain(super::Error),
}
impl From<super::Error> for Rejection {
    fn from(error: super::Error) -> Self {
        Self::Domain(error)
    }
}
pub type Decision<T> = std::result::Result<T, Rejection>;
use Rejection::*;

/// Trusted host policy. Counts include suspended memberships and, for
/// organization storage, former members whose IDs can be reactivated.
#[derive(Clone, Copy)]
pub struct Limits {
    pub per_user: usize,
    pub members: usize,
    pub pending: usize,
}

/// A proposal for one durable transaction. The actor, time, affected
/// resource, scope and command identifier belong in the host's audit.
pub struct Change {
    pub organization: Option<Value>,
    pub membership: Option<Value>,
    pub invitation: Option<Invitation>,
    pub action: &'static str,
    pub subject: String,
    pub response: Value,
}
fn stamp(date: &str) -> Decision<f64> {
    ubeeq_ecmascript_date::parse(date, &super::Utc).ok_or(Inconsistent)
}
fn field<'a>(v: &'a Value, key: &str) -> Decision<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !super::trim(s).is_empty())
        .ok_or(Inconsistent)
}
fn next_revision(value: &Value) -> Decision<u64> {
    revision(&value["revision"])
        .filter(|n| *n < 9_007_199_254_740_991)
        .map(|n| n + 1)
        .ok_or(Inconsistent)
}

pub fn create(
    organization_id: &str,
    membership_id: &str,
    user: &str,
    display_name: &str,
    now: &str,
    current_memberships: usize,
    limits: Limits,
) -> Decision<Change> {
    if [organization_id, membership_id, user]
        .iter()
        .any(|s| super::trim(s).is_empty())
    {
        return Err(Inconsistent);
    }
    if super::trim(display_name).is_empty() {
        return Err(InvalidField);
    }
    if current_memberships >= limits.per_user || limits.members == 0 {
        return Err(MembershipLimit);
    }
    let response = super::prepare_organization_creation(
        &json!({
            "organizationId":organization_id,"membershipId":membership_id,"creatorUserId":user,
            "displayName":display_name,"now":now
        }),
        &super::Utc,
    )?;
    Ok(Change {
        organization: Some(response["organization"].clone()),
        membership: Some(response["ownerMembership"].clone()),
        invitation: None,
        action: "organization.created",
        subject: membership_id.to_owned(),
        response,
    })
}

/// All memberships, including inactive records, for one organization. The
/// authoritative storage adapter must check completeness before calling.
pub struct Directory<'a> {
    org: &'a Value,
    members: BTreeMap<&'a str, &'a Value>,
    by_user: BTreeMap<&'a str, &'a Value>,
    limits: Limits,
}
impl<'a> Directory<'a> {
    pub fn load(org: &'a Value, members: &'a [Value], limits: Limits) -> Decision<Self> {
        if org["state"] != "active" {
            return Err(Denied);
        }
        if !identifier(&org["id"])
            || !identifier(&org["displayName"])
            || revision(&org["revision"]).is_none()
            || members.len() > limits.members
        {
            return Err(Inconsistent);
        }
        let mut by_id = BTreeMap::new();
        let mut by_user = BTreeMap::new();
        for m in members {
            if !membership(m)
                || m["organizationId"] != org["id"]
                || by_id.insert(field(m, "id")?, m).is_some()
                || by_user.insert(field(m, "userId")?, m).is_some()
            {
                return Err(Inconsistent);
            }
        }
        if !members.iter().any(|m| m["role"] == "owner" && active(m)) {
            return Err(Inconsistent);
        }
        Ok(Self {
            org,
            members: by_id,
            by_user,
            limits,
        })
    }

    fn acting(&self, user: &str, admin: bool) -> Decision<&'a Value> {
        self.by_user
            .get(user)
            .copied()
            .filter(|m| active(m) && (!admin || administrator(m)))
            .ok_or(Denied)
    }
    /// Administrative readers receive the membership inventory in key order.
    /// Other readers receive their own membership only.
    pub fn state(&self, user: &str) -> Decision<Value> {
        let actor = self.acting(user, false)?;
        let visible = if administrator(actor) {
            self.members.values().copied().collect()
        } else {
            vec![actor]
        };
        Ok(json!({"organization":self.org,"membership":actor,"members":visible}))
    }

    pub fn change_member(
        &self,
        user: &str,
        member_id: &str,
        body: &Value,
        now: &str,
    ) -> Decision<Change> {
        let actor = self.acting(user, true)?;
        let previous = *self.members.get(member_id).ok_or(Denied)?;
        if revision(&previous["revision"]) != revision(&body["revision"]) {
            return Err(Stale);
        }
        if !matches!(
            body["role"].as_str(),
            Some("owner" | "administrator" | "member" | "billing_manager")
        ) || !matches!(
            body["status"].as_str(),
            Some("active" | "suspended" | "ended")
        ) {
            return Err(InvalidRole);
        }
        if (previous["role"] != "owner" && body["role"] == "owner")
            || (previous["status"] == "ended" && body["status"] != "ended")
        {
            return Err(ExplicitAcceptanceRequired);
        }
        let mut next = previous.clone();
        next["status"] = body["status"].clone();
        next["role"] = body["role"].clone();
        next["revision"] = json!(next_revision(previous)?);
        if next["status"] == "ended" {
            stamp(now)?;
            next["endedAt"] = json!(now);
        }
        let owners = self
            .members
            .values()
            .filter(|m| m["role"] == "owner" && active(m))
            .count();
        super::validate_membership_change(
            &json!({"actor":actor,"current":previous,"next":next,"activeOwnerCount":owners}),
        )?;
        Ok(Change {
            organization: None,
            membership: Some(next.clone()),
            invitation: None,
            action: "membership.changed",
            subject: member_id.to_owned(),
            response: next,
        })
    }
}
fn administrator(m: &Value) -> bool {
    matches!(m["role"].as_str(), Some("owner" | "administrator"))
}

/// Join server-loaded account memberships to their organizations. An
/// inactive organization is listed so the account can see its status, but
/// Directory::load cannot open it for administration.
pub fn list<'a>(
    user: &str,
    entries: impl IntoIterator<Item = (&'a Value, &'a Value)>,
    limits: Limits,
) -> Decision<Vec<Value>> {
    if crate::trim(user).is_empty() {
        return Err(Denied);
    }
    let mut results = BTreeMap::new();
    for (org, member) in entries {
        let id = field(org, "id")?;
        if !membership(member)
            || member["userId"] != user
            || member["organizationId"] != id
            || revision(&org["revision"]).is_none()
            || !matches!(
                org["state"].as_str(),
                Some("active" | "suspended" | "closing" | "closed")
            )
        {
            return Err(Inconsistent);
        }
        if active(member)
            && results
                .insert(id, json!({"organization":org,"membership":member}))
                .is_some()
        {
            return Err(Inconsistent);
        }
    }
    Ok(results.into_values().take(limits.per_user).collect())
}
