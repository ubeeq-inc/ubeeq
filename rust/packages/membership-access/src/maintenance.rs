//! Expiry and account recheck decisions for a trusted maintenance worker.
//! Input is a complete, revision-bound view of one tenant and home cell.
//! The caller provides the same clock and timestamp representation for
//! every record. No secret, callback payload or personal profile is used.
use super::valid_id;
use std::collections::HashSet;

/// Maintenance may span several Creators in one tenant. Its result cannot
/// authorize a Creator operation, an account lookup or content delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition<'a> {
    pub tenant: &'a str,
    pub cell: &'a str,
}

#[derive(Clone, Copy)]
pub enum Record<'a, T> {
    Grant {
        id: &'a str,
        account: &'a str,
        active: bool,
        expires: T,
        recheck: Option<T>,
    },
    Link {
        account: &'a str,
        linked: bool,
        verified: bool,
    },
    /// A submitted exchange remains reconciliation evidence after timeout.
    Attempt {
        key: &'a str,
        expires: T,
        submitted: bool,
    },
    /// Expiry is the end of the host's delivery deduplication window.
    /// An unfinished operation must keep its evidence beyond this time.
    Delivery {
        key: &'a str,
        expires: T,
        finished: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change<'a> {
    /// Change state and append an audit together. Keep the grant.
    ExpireGrant {
        id: &'a str,
        account: &'a str,
    },
    RemoveAttempt(&'a str),
    RemoveDelivery(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Partition,
    Identity,
    Duplicate,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub partition: Partition<'a>,
    pub changes: Vec<Change<'a>>,
    /// Stable first occurrence among due grants, then unverified links.
    /// Recheck current authority and link state before scheduling work.
    pub due_accounts: Vec<&'a str>,
}

/// Evaluate expiry first. Every effects batch must be applied against the
/// original revision. After any partial commit, read the new revision and
/// plan again. Do not expose the account list through a health endpoint.
pub fn plan<'a, T: Ord>(
    partition: Partition<'a>,
    now: T,
    records: impl IntoIterator<Item = (Partition<'a>, Record<'a, T>)>,
) -> Result<Plan<'a>, Error> {
    if !valid_id(partition.tenant) || !valid_id(partition.cell) {
        return Err(Error::Partition);
    }
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    let mut due_accounts = Vec::new();
    let mut unverified = Vec::new();
    for (scope, record) in records {
        if scope != partition {
            return Err(Error::Partition);
        }
        let key = match &record {
            Record::Grant { id, .. } => *id,
            Record::Link { account, .. } => *account,
            Record::Attempt { key, .. } | Record::Delivery { key, .. } => *key,
        };
        if !valid_id(key) {
            return Err(Error::Identity);
        }
        if !seen.insert((std::mem::discriminant(&record), key)) {
            return Err(Error::Duplicate);
        }
        match record {
            Record::Grant {
                id,
                account,
                active,
                expires,
                recheck,
            } => {
                if !valid_id(account) {
                    return Err(Error::Identity);
                }
                if active && expires <= now {
                    changes.push(Change::ExpireGrant { id, account });
                } else if active && recheck.is_some_and(|at| at <= now) {
                    due_accounts.push(account);
                }
            }
            Record::Link {
                account,
                linked: true,
                verified: false,
            } => unverified.push(account),
            Record::Attempt {
                key,
                expires,
                submitted: false,
            } if expires <= now => changes.push(Change::RemoveAttempt(key)),
            Record::Delivery {
                key,
                expires,
                finished: true,
            } if expires <= now => changes.push(Change::RemoveDelivery(key)),
            _ => {}
        }
    }
    due_accounts.extend(unverified);
    let mut emitted = HashSet::new();
    due_accounts.retain(|id| emitted.insert(*id));
    Ok(Plan {
        partition,
        changes,
        due_accounts,
    })
}
