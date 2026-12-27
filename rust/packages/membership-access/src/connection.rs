//! Plan local changes to a membership connection. Never accept a claimed
//! owner, campaign inventory or authority from the request. Use one
//! complete, revision-bound partition for every input below.
use crate::{Group, maintenance::Partition, valid_id};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Scope,
    Identity,
    Owner,
    Campaign,
    Ambiguous,
    Group,
}

#[derive(Clone, Copy)]
pub struct Connection<'a> {
    pub partition: Partition<'a>,
    pub id: &'a str,
    pub owner: &'a str,
}
#[derive(Clone, Copy)]
pub struct Campaign<'a> {
    pub partition: Partition<'a>,
    pub id: &'a str,
    pub connection: &'a str,
}

pub struct Owned<'a> {
    link: Connection<'a>,
    campaigns: Vec<&'a str>,
    ids: HashSet<&'a str>,
}

impl<'a> Connection<'a> {
    /// A shared account can be bound to several Creators in one partition.
    /// Ownership of the account does not confer any Creator role.
    pub fn owned(
        self,
        home: Partition<'_>,
        actor: &str,
        campaigns: impl IntoIterator<Item = Campaign<'a>>,
    ) -> Result<Owned<'a>, Error> {
        if self.partition != home || !valid_id(home.tenant) || !valid_id(home.cell) {
            return Err(Error::Scope);
        }
        if !valid_id(self.id) || !valid_id(self.owner) {
            return Err(Error::Identity);
        }
        if self.owner != actor {
            return Err(Error::Owner);
        }
        let mut input = HashSet::new();
        let mut linked = vec![];
        for row in campaigns {
            if row.partition != home {
                return Err(Error::Scope);
            }
            if !valid_id(row.id) || !valid_id(row.connection) {
                return Err(Error::Identity);
            }
            if !input.insert(row.id) {
                return Err(Error::Ambiguous);
            }
            if row.connection == self.id {
                linked.push(row.id)
            }
        }
        Ok(Owned {
            link: self,
            ids: linked.iter().copied().collect(),
            campaigns: linked,
        })
    }
}

/// The host supplies the original group for an active mapping. A missing
/// group on an unrelated connection does not affect this account.
pub enum Dependent<'a> {
    Mapping {
        id: &'a str,
        campaign: &'a str,
        owner: &'a str,
        group_id: &'a str,
        group: Option<Group<'a>>,
        active: bool,
    },
    Grant {
        key: &'a str,
        campaign: &'a str,
        active: bool,
    },
    Attempt {
        key: &'a str,
        connection: &'a str,
        owner: &'a str,
        submitted: bool,
        fenced: bool,
    },
}

/// Required effects of a disconnect. The host must also fence the connection
/// generation, clear credentials and prevent new dispatch. Commit only after
/// verifying each affected Creator and the original account binding.
#[derive(Debug, PartialEq, Eq)]
pub struct Disconnect<'a> {
    pub connection: &'a str,
    pub campaigns: Vec<&'a str>,
    pub mappings: Vec<&'a str>,
    pub grants: Vec<&'a str>,
    pub cancel_attempts: Vec<&'a str>,
    pub fence_exchanges: Vec<&'a str>,
    pub affected_creators: Vec<&'a str>,
}

impl<'a> Owned<'a> {
    /// Filter requested capabilities through the host's supported list.
    /// Campaigns must already belong to the connection. Return distinct
    /// campaign IDs in request order and preserve capability order.
    pub fn selection<'b>(
        &self,
        requested: &[&'b str],
        supported: &[&str],
        campaigns: &[&'b str],
    ) -> Result<(Vec<&'b str>, Vec<&'b str>), Error> {
        let mut seen = HashSet::new();
        let mut selected = vec![];
        for &id in campaigns {
            if !self.ids.contains(id) {
                return Err(Error::Campaign);
            }
            if seen.insert(id) {
                selected.push(id)
            }
        }
        let allowed = requested
            .iter()
            .copied()
            .filter(|id| valid_id(id) && supported.contains(id))
            .collect();
        Ok((allowed, selected))
    }

    pub fn disconnect(
        self,
        rows: impl IntoIterator<Item = (Partition<'a>, Dependent<'a>)>,
    ) -> Result<Disconnect<'a>, Error> {
        let mut result = Disconnect {
            connection: self.link.id,
            campaigns: self.campaigns,
            mappings: vec![],
            grants: vec![],
            cancel_attempts: vec![],
            fence_exchanges: vec![],
            affected_creators: vec![],
        };
        let mut seen = HashSet::new();
        let mut creators = HashSet::new();
        for (home, record) in rows {
            if home != self.link.partition {
                return Err(Error::Scope);
            }
            let id = match &record {
                Dependent::Mapping { id, .. } => *id,
                Dependent::Grant { key, .. } | Dependent::Attempt { key, .. } => *key,
            };
            if !valid_id(id) {
                return Err(Error::Identity);
            }
            if !seen.insert((std::mem::discriminant(&record), id)) {
                return Err(Error::Ambiguous);
            }
            match record {
                Dependent::Mapping {
                    id,
                    campaign,
                    owner,
                    group_id,
                    group,
                    active: true,
                } if self.ids.contains(campaign) => {
                    let group = group.ok_or(Error::Group)?;
                    if owner != self.link.owner
                        || group.owner != owner
                        || group.id != group_id
                        || !valid_id(group.id)
                        || !group.scope.valid()
                        || group.scope.tenant != home.tenant
                        || group.scope.cell != home.cell
                    {
                        return Err(Error::Group);
                    }
                    if creators.insert(group.scope.creator) {
                        result.affected_creators.push(group.scope.creator)
                    }
                    result.mappings.push(id)
                }
                Dependent::Grant {
                    key,
                    campaign,
                    active: true,
                } if self.ids.contains(campaign) => result.grants.push(key),
                Dependent::Attempt {
                    key,
                    connection,
                    owner,
                    submitted,
                    fenced,
                } if connection == self.link.id && owner == self.link.owner => {
                    match (submitted, fenced) {
                        (true, false) => result.fence_exchanges.push(key),
                        (false, false) => result.cancel_attempts.push(key),
                        (true, true) => {}
                        (false, true) => return Err(Error::Ambiguous),
                    }
                }
                _ => {}
            }
        }
        Ok(result)
    }
}
