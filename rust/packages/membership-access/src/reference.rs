//! Decide which local metadata may change when reviewing a saved post.
//! The caller supplies verified authority, not request fields. This library
//! never fetches content, writes a Work or enables publication.
use super::{
    companion::{Campaign, Post, Previous, Work},
    valid_id,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    Description,
}

#[derive(Clone, Copy)]
pub enum Strategy<'a> {
    KeepLocal,
    AcceptRemote,
    Selected(&'a [Field]),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Reference,
    Revision,
    Conflict,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Resolution<'a> {
    pub accepted: &'a [Field],
    /// None acknowledges the source without rewriting the Work.
    pub next_revision: Option<u64>,
}

impl Work<'_> {
    /// Acknowledgment always requires edit access to the currently mapped
    /// Work, even when the caller elects to keep all local fields.
    pub fn resolve_reference<'a>(
        &self,
        campaign: &Campaign<'_>,
        post: &Post<'_>,
        revision: u64,
        strategy: Strategy<'a>,
    ) -> Result<Resolution<'a>, Error> {
        self.map_reference(campaign, post, Previous::Found(*self))
            .map_err(|_| Error::Reference)?;
        let accepted: &[Field] = match strategy {
            Strategy::KeepLocal => &[],
            Strategy::AcceptRemote => &[Field::Title, Field::Description],
            Strategy::Selected(list) => list,
        };
        let next_revision = if accepted.is_empty() {
            None
        } else {
            Some(revision.checked_add(1).ok_or(Error::Revision)?)
        };
        Ok(Resolution {
            accepted,
            next_revision,
        })
    }
}

/// Reuse a live local record, repair only the reference, or create a new
/// draft. Work IDs are scoped to the selected Creator by the caller.
#[derive(Debug, PartialEq, Eq)]
pub enum Import<'a> {
    Mapped(&'a str),
    Associate(&'a str),
    Draft,
}

impl Post<'_> {
    /// Supply the verified actor with creation permission, a lookup of
    /// the existing association, and the complete set of matches for the
    /// remote identity in that Creator's source namespace. A failed lookup
    /// must never be passed as absence. Multiple matches require review.
    pub fn import<'a>(
        &self,
        campaign: &Campaign<'_>,
        actor: &str,
        previous: Previous<'a>,
        matches: impl IntoIterator<Item = Work<'a>>,
    ) -> Result<Import<'a>, Error> {
        let scope = campaign.source.scope;
        if !scope.valid()
            || !valid_id(actor)
            || actor != campaign.source.owner
            || !campaign.source.usable
            || self.tenant != scope.tenant
            || self.cell != scope.cell
            || !valid_id(self.source)
            || !valid_id(self.campaign)
            || self.source != campaign.source.id
            || self.campaign != campaign.id
        {
            return Err(Error::Reference);
        }
        let usable =
            |w: &Work<'_>| w.authorized() && !w.deleted && w.actor == actor && w.scope == scope;
        match (self.previous_work, previous) {
            (None, Previous::Unmapped) => {}
            (Some(id), Previous::Missing(confirmed)) if valid_id(id) && id == confirmed => {}
            (Some(id), Previous::Found(w)) if id == w.id && usable(&w) => {
                return Ok(Import::Mapped(w.id));
            }
            _ => return Err(Error::Conflict),
        }
        let mut candidates = matches.into_iter();
        match candidates.next() {
            None => Ok(Import::Draft),
            Some(w)
                if usable(&w)
                    && Some(w.id) != self.previous_work
                    && candidates.next().is_none() =>
            {
                Ok(Import::Associate(w.id))
            }
            _ => Err(Error::Conflict),
        }
    }
}

/// Choose a stable ASCII slug without reusing a historical name. The host
/// supplies its own base for titles with no usable letters or numbers. It
/// must guard the complete slug history when committing a new Work.
pub fn available_slug<'a>(
    title: &str,
    fallback: &str,
    used: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let normalized = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = if normalized.is_empty() {
        if fallback.is_empty()
            || fallback.len() > 120
            || !fallback
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return None;
        }
        fallback
    } else {
        &normalized[..normalized.len().min(120)]
    };
    let used: std::collections::HashSet<_> = used.into_iter().collect();
    if !used.contains(base) {
        return Some(base.to_owned());
    }
    (2..)
        .map(|n: usize| format!("{base}-{n}"))
        .find(|s| !used.contains(s.as_str()))
}
