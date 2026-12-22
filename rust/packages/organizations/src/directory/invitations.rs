use super::*;

/// Private storage row. `declined` comes from immutable audit evidence.
/// Keep issuer authority at its recorded revision through acceptance.
#[derive(Clone)]
pub struct Invitation {
    pub record: Value,
    pub inviter_revision: u64,
    pub declined: bool,
}
/// The issuer supplies a fresh digest. Plaintext never enters this library.
pub struct Issue<'a> {
    pub digest: &'a str,
    pub expires_at: &'a str,
}
impl Issue<'_> {
    fn check(&self, now: &str) -> Decision<()> {
        if super::super::trim(self.digest).is_empty() || stamp(self.expires_at)? <= stamp(now)? {
            return Err(Inconsistent);
        }
        Ok(())
    }
}
impl Invitation {
    pub(super) fn check(&self, org: &Value) -> Decision<()> {
        let v = &self.record;
        if v["organizationId"] != org["id"] {
            return Err(Denied);
        }
        if ![
            "id",
            "inviterMembershipId",
            "normalizedRecipientAddress",
            "tokenHash",
        ]
        .iter()
        .all(|k| identifier(&v[*k]))
            || !(1..=9_007_199_254_740_991).contains(&self.inviter_revision)
            || revision(&v["revision"]).is_none()
            || !matches!(
                v["proposedRole"].as_str(),
                Some("administrator" | "member" | "billing_manager")
            )
            || !matches!(
                v["state"].as_str(),
                Some("pending" | "accepted" | "expired" | "revoked")
            )
            || !v["proposedWorkspaceGrants"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || (self.declined && v["state"] != "revoked")
        {
            return Err(Inconsistent);
        }
        stamp(field(v, "expiresAt")?)?;
        Ok(())
    }
    pub(super) fn pending(&self, now: &str) -> Decision<bool> {
        Ok(self.record["state"] == "pending"
            && stamp(field(&self.record, "expiresAt")?)? > stamp(now)?)
    }
    // Allowlist the original administrative response even if an adapter
    // has persisted other private recovery data alongside the digest.
    pub(super) fn safe(&self) -> Value {
        let mut view = json!({});
        for name in [
            "id",
            "organizationId",
            "normalizedRecipientAddress",
            "proposedRole",
            "proposedWorkspaceGrants",
            "inviterMembershipId",
            "expiresAt",
            "state",
            "revision",
        ] {
            view[name] = self.record[name].clone();
        }
        view
    }
    pub(super) fn commit(self, action: &'static str, response: Value) -> Decision<Change> {
        Ok(Change {
            subject: field(&self.record, "id")?.to_owned(),
            action,
            response,
            invitation: Some(self),
            membership: None,
            organization: None,
        })
    }
}

impl Directory<'_> {
    pub fn invitations(&self, user: &str, rows: &[Invitation], now: &str) -> Decision<Vec<Value>> {
        self.acting(user, true)?;
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        for row in rows {
            row.check(self.org)?;
            if !seen.insert(field(&row.record, "id")?) {
                return Err(Inconsistent);
            }
            if row.pending(now)? {
                pending.push(row.safe());
            }
        }
        pending.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        pending.truncate(self.limits.pending);
        Ok(pending)
    }

    pub fn invite(&self, user: &str, input: NewInvitation<'_>, now: &str) -> Decision<Change> {
        let inviter = self.acting(user, true)?;
        let NewInvitation {
            id,
            address,
            role,
            issue,
            pending,
        } = input;
        if !matches!(role, "member" | "administrator" | "billing_manager") {
            return Err(InvalidRole);
        }
        if role == "administrator" && inviter["role"] != "owner" {
            return Err(Denied);
        }
        if pending >= self.limits.pending {
            return Err(InvitationLimit);
        }
        issue.check(now)?;
        let invitation = Invitation {
            record: json!({"id":id,"organizationId":self.org["id"],"inviterMembershipId":inviter["id"],
               "normalizedRecipientAddress":address,"proposedRole":role,"proposedWorkspaceGrants":[],
               "tokenHash":issue.digest,"expiresAt":issue.expires_at,"state":"pending","revision":1}),
            inviter_revision: revision(&inviter["revision"]).ok_or(Inconsistent)?,
            declined: false,
        };
        invitation.check(self.org)?;
        let response = invitation.safe();
        invitation.commit("invitation.created", response)
    }

    fn administrator_for<'a>(
        &'a self,
        user: &str,
        row: &Invitation,
        expected: &Value,
    ) -> Decision<&'a Value> {
        let actor = self.acting(user, true)?;
        row.check(self.org)?;
        if row.record["proposedRole"] == "administrator" && actor["role"] != "owner" {
            return Err(Denied);
        }
        if revision(expected) != revision(&row.record["revision"])
            || row.record["state"] != "pending"
        {
            return Err(Stale);
        }
        Ok(actor)
    }

    pub fn resend(
        &self,
        user: &str,
        row: &Invitation,
        expected: &Value,
        issue: Issue<'_>,
        now: &str,
    ) -> Decision<Change> {
        let actor = self.administrator_for(user, row, expected)?;
        if !row.pending(now)? {
            return Err(Stale);
        }
        issue.check(now)?;
        if row.record["tokenHash"] == issue.digest {
            return Err(Inconsistent);
        }
        let mut next = row.clone();
        next.record["revision"] = json!(next_revision(&row.record)?);
        next.record["tokenHash"] = json!(issue.digest);
        next.record["expiresAt"] = json!(issue.expires_at);
        next.record["inviterMembershipId"] = actor["id"].clone();
        next.inviter_revision = revision(&actor["revision"]).ok_or(Inconsistent)?;
        let response = next.safe();
        next.commit("invitation.resent", response)
    }
    pub fn revoke(&self, user: &str, row: &Invitation, expected: &Value) -> Decision<Change> {
        self.administrator_for(user, row, expected)?;
        let mut next = row.clone();
        next.record["state"] = json!("revoked");
        next.record["revision"] = json!(next_revision(&row.record)?);
        let response = next.safe();
        next.commit("invitation.revoked", response)
    }
}

pub struct NewInvitation<'a> {
    pub id: &'a str,
    pub address: &'a str,
    pub role: &'a str,
    pub issue: Issue<'a>,
    /// Number of pending, unexpired invitations in the same snapshot.
    pub pending: usize,
}
