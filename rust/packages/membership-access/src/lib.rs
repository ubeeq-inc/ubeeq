//! Request-local membership decisions. Hosts supply the current, complete
//! policy records from one trusted partition. Decisions never lift other
//! visibility, moderation, or storage restrictions.

pub mod companion;
pub mod connection;
pub mod maintenance;
pub mod reference;

/// Match a verified inventory of tiers or benefits to a selection. An empty
/// selection covers all members. It does not establish membership itself.
pub fn matches_selection<T: PartialEq>(
    active: bool,
    held: bool,
    selected: &[T],
    verified: &[T],
) -> bool {
    active && !held && (selected.is_empty() || selected.iter().any(|id| verified.contains(id)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub cell: &'a str,
    pub creator: &'a str,
}

impl Scope<'_> {
    fn valid(self) -> bool {
        [self.tenant, self.cell, self.creator]
            .into_iter()
            .all(valid_id)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id
}

#[derive(Clone, Copy)]
pub struct Group<'a> {
    pub scope: Scope<'a>,
    pub id: &'a str,
    pub owner: &'a str,
    pub active: bool,
}

/// The caller evaluates provider-specific states. A temporary failure can
/// keep a prior grant usable only until its original expiry.
pub struct Source<'a> {
    pub scope: Scope<'a>,
    pub id: &'a str,
    pub owner: &'a str,
    pub usable: bool,
}

pub struct Mapping<'a> {
    pub scope: Scope<'a>,
    pub id: &'a str,
    pub owner: &'a str,
    pub group: &'a str,
    pub source: &'a str,
    pub version: u64,
    pub active: bool,
    pub held: bool,
}

pub struct Grant<'a, T> {
    pub scope: Scope<'a>,
    pub account: &'a str,
    pub group: &'a str,
    pub source: &'a str,
    pub mapping: &'a str,
    pub version: u64,
    pub active: bool,
    pub expires_at: T,
}

#[derive(Clone, Copy)]
pub struct Viewer<'a> {
    pub scope: Scope<'a>,
    /// Current authenticated local identity, independent of account linking.
    pub account: Option<&'a str>,
    /// Local account named by the current verified membership link.
    pub linked: Option<&'a str>,
}

/// One possible source of access to a group. The host joins these by the
/// persisted record identifiers. Conflicting bindings fail closed.
pub struct Evidence<'a, T> {
    pub source: Source<'a>,
    pub mapping: Mapping<'a>,
    pub grant: Grant<'a, T>,
}

impl Group<'_> {
    fn available(self, scope: Scope<'_>) -> bool {
        scope.valid()
            && scope == self.scope
            && self.active
            && valid_id(self.id)
            && valid_id(self.owner)
    }
    /// Validate the current rule even when there is no individual grant.
    pub fn accepts(self, source: &Source<'_>, mapping: &Mapping<'_>) -> bool {
        self.available(mapping.scope)
            && source.scope == self.scope
            && source.usable
            && mapping.active
            && !mapping.held
            && mapping.version > 0
            && valid_id(mapping.id)
            && valid_id(source.id)
            && self.owner == source.owner
            && self.owner == mapping.owner
            && mapping.source == source.id
            && mapping.group == self.id
    }
}

/// A positive expiry is the latest surviving grant for this target. Recheck
/// the revision and time before using it. Never extend it during a retry.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Decision<T> {
    PublicPreview,
    Active(T),
    AuthenticationRequired,
    EntitlementRequired,
}
impl Viewer<'_> {
    /// Return the original expiry only when every binding is still valid.
    pub fn expiry<T: Copy + Ord>(self, group: Group<'_>, e: &Evidence<'_, T>, now: T) -> Option<T> {
        let account = self.account.filter(|s| valid_id(s))?;
        let grant = &e.grant;
        (self.linked == Some(account)
            && grant.account == account
            && self.scope == grant.scope
            && self.scope == group.scope
            && group.accepts(&e.source, &e.mapping)
            && grant.active
            && grant.expires_at > now
            && grant.source == e.source.id
            && grant.group == group.id
            && grant.mapping == e.mapping.id
            && grant.version == e.mapping.version)
            .then_some(grant.expires_at)
    }

    /// Match a single already-selected resource. Supply all its assignments
    /// from the same current snapshot. Only explicit previews are public.
    pub fn decide<'a, T: Copy + Ord>(
        self,
        preview: bool,
        now: T,
        assignments: impl IntoIterator<Item = Assignment<'a, T>>,
    ) -> Decision<T> {
        let mut until = None;
        for assignment in assignments {
            if !assignment.group.available(self.scope) {
                continue;
            }
            if preview && assignment.public_previews {
                return Decision::PublicPreview;
            }
            for evidence in &assignment.evidence {
                until = until.max(self.expiry(assignment.group, evidence, now));
            }
        }
        match until {
            Some(time) => Decision::Active(time),
            None if self.account.is_some_and(valid_id) => Decision::EntitlementRequired,
            None => Decision::AuthenticationRequired,
        }
    }
}

pub struct Assignment<'a, T> {
    pub group: Group<'a>,
    pub public_previews: bool,
    pub evidence: Vec<Evidence<'a, T>>,
}
