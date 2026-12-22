use super::*;
use crate::{Utc, prepare_invitation_acceptance};

/// Identity and verified address come only from the active account.
pub struct Recipient<'a> {
    pub user_id: &'a str,
    pub verified_address: Option<&'a str>,
}
pub struct Acceptance<'a> {
    pub recipient: Recipient<'a>,
    pub digest: &'a str,
    pub new_membership_id: &'a str,
    pub current_memberships: usize,
    /// Verify the account of the invitation's original issuer. The
    /// membership and its captured revision are checked separately.
    pub active_inviter_user: &'a str,
}

impl Directory<'_> {
    fn recipient(&self, actor: &Recipient<'_>, row: &Invitation) -> Decision<()> {
        row.check(self.org)?;
        if crate::trim(actor.user_id).is_empty() {
            return Err(Denied);
        }
        let address = actor
            .verified_address
            .filter(|s| !s.is_empty())
            .ok_or(VerifyAddress)?;
        if row.record["normalizedRecipientAddress"] != address {
            return Err(WrongRecipient);
        }
        Ok(())
    }
    pub fn recipient_view(
        &self,
        actor: &Recipient<'_>,
        row: &Invitation,
        now: &str,
    ) -> Decision<Value> {
        self.recipient(actor, row)?;
        let current = &row.record;
        let state = if row.declined {
            "declined"
        } else if current["state"] == "pending" && !row.pending(now)? {
            "expired"
        } else {
            field(current, "state")?
        };
        Ok(
            json!({"id":current["id"],"organizationId":self.org["id"],"organizationName":self.org["displayName"],
           "recipientEmail":current["normalizedRecipientAddress"],"role":current["proposedRole"],
           "expiresAt":current["expiresAt"],"state":state}),
        )
    }
    pub fn decline(
        &self,
        actor: &Recipient<'_>,
        row: &Invitation,
        digest: &str,
        now: &str,
    ) -> Decision<Change> {
        self.recipient(actor, row)?;
        if row.record["tokenHash"] != digest {
            return Err(Denied);
        }
        if !row.pending(now)? {
            return Err(ClosedInvitation);
        }
        let mut next = row.clone();
        next.record["state"] = json!("revoked");
        next.record["revision"] = json!(next_revision(&row.record)?);
        next.declined = true;
        next.commit("invitation.declined", json!({"state":"declined"}))
    }
    pub fn accept(&self, request: Acceptance<'_>, row: &Invitation, now: &str) -> Decision<Change> {
        let actor = &request.recipient;
        self.recipient(actor, row)?;
        let inviter = self
            .members
            .get(field(&row.record, "inviterMembershipId")?)
            .ok_or(Denied)?;
        if row.record["tokenHash"] != request.digest
            || inviter["userId"] != request.active_inviter_user
            || revision(&inviter["revision"]) != Some(row.inviter_revision)
        {
            return Err(Denied);
        }
        let old = self.by_user.get(actor.user_id);
        if (old.is_none() && self.members.len() >= self.limits.members)
            || request.current_memberships >= self.limits.per_user
        {
            return Err(MembershipLimit);
        }
        next_revision(&row.record)?;
        let mut input = json!({"organization":self.org,"invitation":row.record,"inviter":inviter,
          "recipient":{"userId":actor.user_id,"normalizedVerifiedAddress":actor.verified_address,"tokenHash":request.digest},
          "now":now,"workspaceOwnership":[],"newMembershipId":request.new_membership_id});
        if let Some(member) = old {
            next_revision(member)?;
            input["existingMembership"] = (*member).clone();
        } else if self.members.contains_key(request.new_membership_id) {
            return Err(Inconsistent);
        }
        let proposal = prepare_invitation_acceptance(&input, &Utc)?;
        // Workspace activation is a separate, explicit workflow. Do not
        // silently discard a grant if the contract expands later.
        if !proposal["grants"].as_array().is_some_and(Vec::is_empty) {
            return Err(Inconsistent);
        }
        let mut next = row.clone();
        next.record = proposal["invitation"].clone();
        let response = json!({"invitation":next.safe(),"membership":proposal["membership"]});
        let mut change = next.commit("invitation.accepted", response)?;
        change.membership = Some(proposal["membership"].clone());
        Ok(change)
    }
}
