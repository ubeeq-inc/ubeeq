//! Bounded cleanup of consumed or expired Discord setup sessions.
//! The vault owns immutable reference validation and conditional revocation.
//! No credential leaves the vault and no external call runs in a transaction.
use super::{Error, Records, Result, Store};
use time::OffsetDateTime;
use ubeeq_commerce::member::session::discord::Setup;

/// Result of a read-only lookup in the deployment's own private vault.
pub enum Lookup<T> {
    /// Reference ownership or the object generation cannot be established.
    Conflict,
    /// The exact, valid, never-reassigned reference is already absent.
    Absent,
    /// A token for a conditional change to this particular vault object.
    Found(T),
}

/// Bind once to the deployment's storage policy. Do not log references.
/// Every write must use a new, immutable object identity. Revoke only the
/// observed version. A timeout, unknown result or lost reply is an error.
pub trait Vault: Sync {
    type Ticket: Send;
    fn deployment(&self) -> &str;
    /// Reject an invalid owner or reference before attempting any lookup.
    fn lookup(
        &self,
        owner: &str,
        reference: &str,
    ) -> impl Future<Output = Result<Lookup<Self::Ticket>>> + Send;
    /// Success means this version is confirmed revoked or already absent.
    fn revoke(&self, ticket: Self::Ticket) -> impl Future<Output = Result<()>> + Send;
}

/// Aggregate counts for this pass. A conflict requires investigation.
/// Retryable failures keep their durable setup records for the next scan.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub removed: usize,
    pub conflicts: usize,
    pub retryable: usize,
    pub remaining: usize,
}

fn owner<'a>(tx: &Records<'_>, setup: &'a Setup, at: OffsetDateTime) -> Result<&'a str> {
    let (id, owner) = setup.cleanup_identity(tx, at)?;
    if tx.retained_except_setup(tx.deployment, Some(id))?(setup.reference()) {
        return Err(Error::IdentityConflict);
    }
    Ok(owner)
}

impl Store {
    async fn clean_one<V: Vault>(
        &self,
        vault: &V,
        setup: &Setup,
        clock: &(impl Fn() -> OffsetDateTime + Sync),
    ) -> Result<()> {
        let creator = self.transaction(|tx| owner(tx, setup, clock())).await?;
        match vault.lookup(creator, setup.reference()).await? {
            Lookup::Conflict => return Err(Error::IdentityConflict),
            Lookup::Absent => (),
            Lookup::Found(ticket) => {
                // Authority can change during lookup. The ticket separately
                // fences the object itself across this final read and revoke.
                self.transaction(|tx| owner(tx, setup, clock())).await?;
                vault.revoke(ticket).await?;
            }
        }
        self.transaction(|tx| {
            let now = clock();
            owner(tx, setup, now)?;
            setup.removed(tx, now)
        })
        .await
    }

    /// After the guild configuration transaction commits, clean up just
    /// the authenticated setup supplied to that transaction. Never sweep
    /// other records as part of a user request. A failed cleanup leaves
    /// the committed configuration intact for the scheduler to reconcile.
    pub async fn cleanup_consumed_discord_setup<V: Vault>(
        &self,
        vault: &V,
        pending: &Setup,
        clock: impl Fn() -> OffsetDateTime + Sync,
    ) -> Result<()> {
        if vault.deployment() != self.deployment {
            return Err(Error::ForeignScope);
        }
        if let Some(done) = self
            .transaction(|tx| pending.confirmed_consumption(tx, clock()))
            .await?
        {
            self.clean_one(vault, &done, &clock).await?;
        }
        Ok(())
    }

    /// Inspect up to `limit` setups, rotating the starting point once per
    /// minute so a broken reference cannot indefinitely starve later work.
    /// The caller decides when to retry and how to surface aggregate counts.
    pub async fn cleanup_discord_setups<V: Vault>(
        &self,
        vault: &V,
        limit: usize,
        clock: impl Fn() -> OffsetDateTime + Sync,
    ) -> Result<Report> {
        if vault.deployment() != self.deployment {
            return Err(Error::ForeignScope);
        }
        if !(1..=100).contains(&limit) {
            return Err(Error::InvalidRecord);
        }
        let at = clock();
        let mut pending = self.transaction(|tx| Setup::cleanup(tx, at)).await?;
        let mut report = Report {
            remaining: pending.len().saturating_sub(limit),
            ..Report::default()
        };
        if pending.len() > limit {
            let minute = at.unix_timestamp().div_euclid(60);
            let offset = minute.rem_euclid(pending.len() as i64) as usize;
            pending.rotate_left(offset);
        }
        for setup in pending.iter().take(limit) {
            match self.clean_one(vault, setup, &clock).await {
                Ok(()) => report.removed += 1,
                Err(
                    Error::IdentityConflict
                    | Error::StaleRevision
                    | Error::InvalidRecord
                    | Error::ForeignScope,
                ) => report.conflicts += 1,
                Err(_) => report.retryable += 1,
            }
        }
        Ok(report)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::Duration;

    fn db() -> Records<'static> {
        Records {
            deployment: "tenant",
            state: json!({"connections":{},"records":{"discordSetup":{"a":{
                "id":"a","deploymentId":"tenant","ownerId":"author","environment":"live",
                "credentialReference":"tenant/one","expiresAt":"1970-01-01T00:00:00Z"
            }}}})
            .into(),
        }
    }

    #[test]
    fn only_the_exact_due_record_can_authorize_cleanup() {
        let tx = db();
        let now = OffsetDateTime::UNIX_EPOCH;
        let setup = Setup::cleanup(&tx, now).unwrap().pop().unwrap();
        assert_eq!(owner(&tx, &setup, now), Ok("author"));
        assert_eq!(
            owner(&tx, &setup, now - Duration::SECOND),
            Err(Error::StaleRevision)
        );
        tx.state.borrow_mut()["records"]["discordSetup"]["a"]["subjectId"] = json!("other");
        assert_eq!(owner(&tx, &setup, now), Err(Error::StaleRevision));
        tx.state.borrow_mut()["records"]["discordSetup"] = json!({});
        assert_eq!(owner(&tx, &setup, now), Err(Error::StaleRevision));
    }

    #[test]
    fn consumption_must_be_well_formed_and_in_the_past_or_present() {
        let tx = db();
        let now = OffsetDateTime::UNIX_EPOCH;
        for (stamp, expected) in [
            ("bad", Err(Error::InvalidRecord)),
            ("1970-01-01T00:00:01Z", Err(Error::StaleRevision)),
            ("1970-01-01T00:00:00Z", Ok("author")),
        ] {
            {
                let mut state = tx.state.borrow_mut();
                let row = &mut state["records"]["discordSetup"]["a"];
                row["expiresAt"] = json!("1970-01-01T00:10:00Z");
                row["consumedAt"] = json!(stamp);
            }
            let setup = Setup::cleanup(&tx, now).unwrap().pop().unwrap();
            assert_eq!(owner(&tx, &setup, now), expected);
        }
    }

    #[test]
    fn only_an_exact_transition_within_the_setup_window_can_be_confirmed() {
        let tx = db();
        let at = OffsetDateTime::UNIX_EPOCH;
        tx.state.borrow_mut()["records"]["discordSetup"]["a"]["createdAt"] =
            json!("1969-12-31T23:50:00Z");
        let pending = Setup::cleanup(&tx, at).unwrap().pop().unwrap();
        assert!(matches!(
            pending.confirmed_consumption(&tx, at),
            Err(Error::StaleRevision)
        ));
        for stamp in ["bad", "1969-12-31T23:49:59Z", "1970-01-01T00:00:00Z"] {
            tx.state.borrow_mut()["records"]["discordSetup"]["a"]["consumedAt"] = json!(stamp);
            assert!(pending.confirmed_consumption(&tx, at).is_err());
            assert!(pending.removed(&tx, at).is_err());
        }
        tx.state.borrow_mut()["records"]["discordSetup"]["a"]["consumedAt"] =
            json!("1969-12-31T23:50:00Z");
        assert!(
            pending
                .confirmed_consumption(&tx, at - Duration::minutes(11))
                .is_err()
        );
        let done = pending.confirmed_consumption(&tx, at).unwrap().unwrap();
        assert_eq!(owner(&tx, &done, at), Ok("author"));
        assert!(matches!(
            done.confirmed_consumption(&tx, at),
            Err(Error::StaleRevision)
        ));
        tx.state.borrow_mut()["records"]["discordSetup"]["a"]["customerId"] = json!("different");
        assert!(matches!(
            pending.confirmed_consumption(&tx, at),
            Err(Error::StaleRevision)
        ));
        assert_eq!(done.removed(&tx, at), Err(Error::StaleRevision));
        assert_eq!(pending.removed(&tx, at), Err(Error::StaleRevision));
        tx.state.borrow_mut()["records"]["discordSetup"] = json!({});
        assert!(pending.confirmed_consumption(&tx, at).unwrap().is_none());
    }

    #[test]
    fn exclude_only_the_candidate_even_across_owners_and_environments() {
        let tx = db();
        let now = OffsetDateTime::UNIX_EPOCH;
        let setup = Setup::cleanup(&tx, now).unwrap().pop().unwrap();
        tx.state.borrow_mut()["records"]["discordSetup"]["b"] = json!({
            "id":"b","deploymentId":"tenant","ownerId":"other","environment":"sandbox",
            "credentialReference":"tenant/one","expiresAt":"1970-01-01T00:10:00Z"
        });
        assert_eq!(owner(&tx, &setup, now), Err(Error::IdentityConflict));
        tx.state.borrow_mut()["records"]["discordSetup"]["b"]["credentialReference"] =
            json!("tenant/two");
        assert_eq!(owner(&tx, &setup, now), Ok("author"));
        tx.state.borrow_mut()["records"]["discordSetup"]["b"]["deploymentId"] = json!("elsewhere");
        assert_eq!(owner(&tx, &setup, now), Err(Error::ForeignScope));
    }
}
