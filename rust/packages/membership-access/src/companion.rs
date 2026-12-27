//! Plan a manual companion post for an existing Work. Hosts supply
//! trusted current evidence from one snapshot. A successful decision
//! neither publishes anything nor changes who can read the Work.
use super::{Scope, Source, valid_id};

#[derive(Clone, Copy)]
pub struct Work<'a> {
    pub scope: Scope<'a>,
    pub id: &'a str,
    pub actor: &'a str,
    pub can_edit: bool,
    pub deleted: bool,
}

#[derive(Clone, Copy)]
pub enum Hosted<'a> {
    Scheduled,
    Live(Option<&'a str>),
}

pub struct Publication<'a> {
    pub scope: Scope<'a>,
    pub work: &'a str,
    pub hosted: Hosted<'a>,
}

/// A source authorized for the selected campaign and its complete
/// inventory of tier and benefit identifiers.
pub struct Campaign<'a> {
    pub source: Source<'a>,
    pub id: &'a str,
    pub selectors: &'a [&'a str],
}

pub struct Task<'a> {
    pub scope: Scope<'a>,
    pub owner: &'a str,
    pub work: &'a str,
    pub campaign: &'a str,
}

pub struct Post<'a> {
    pub tenant: &'a str,
    pub cell: &'a str,
    pub source: &'a str,
    pub campaign: &'a str,
    pub previous_work: Option<&'a str>,
}

/// A missing Work requires an authoritative lookup. A failed or denied
/// lookup is never evidence of absence.
pub enum Previous<'a> {
    Unmapped,
    Missing(&'a str),
    Found(Work<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Work,
    Campaign,
    Publication,
    Selector,
    Reference,
    PreviousWork,
}

impl Work<'_> {
    pub(super) fn authorized(&self) -> bool {
        self.scope.valid() && valid_id(self.id) && valid_id(self.actor) && self.can_edit
    }

    fn owns(&self, campaign: &Campaign<'_>) -> bool {
        self.scope == campaign.source.scope
            && campaign.source.owner == self.actor
            && campaign.source.usable
            && valid_id(campaign.source.id)
            && valid_id(campaign.id)
    }

    fn matches(&self, publication: &Publication<'_>) -> bool {
        publication.scope == self.scope && publication.work == self.id
    }

    /// A scheduled publication qualifies for setup. Only a live one
    /// supplies a canonical destination for a manual handoff.
    pub fn eligible(&self, publications: &[Publication<'_>]) -> Result<bool, Error> {
        if !self.authorized() {
            return Err(Error::Work);
        }
        Ok(!self.deleted && publications.iter().any(|p| self.matches(p)))
    }

    pub fn visible(&self, task: &Task<'_>) -> bool {
        self.authorized()
            && self.scope == task.scope
            && self.id == task.work
            && self.actor == task.owner
    }

    /// Preserve the first live publication in the host's stable order.
    /// The URL comes only from trusted native publication evidence.
    pub fn prepare<'a>(
        &self,
        campaign: &Campaign<'_>,
        publications: &[Publication<'a>],
        selected: &[&str],
    ) -> Result<&'a str, Error> {
        if !self.authorized() || self.deleted {
            return Err(Error::Work);
        }
        if !self.owns(campaign) {
            return Err(Error::Campaign);
        }
        let url = publications
            .iter()
            .filter(|p| self.matches(p))
            .find_map(|p| match p.hosted {
                Hosted::Live(url) => Some(url),
                Hosted::Scheduled => None,
            })
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Publication)?;
        if selected
            .iter()
            .any(|id| !valid_id(id) || !campaign.selectors.contains(id))
        {
            return Err(Error::Selector);
        }
        Ok(url)
    }

    /// A post may have an older association. Check the same editor's
    /// permission on the original Work before replacing that association.
    pub fn map(
        &self,
        campaign: &Campaign<'_>,
        task: &Task<'_>,
        post: &Post<'_>,
        previous: Previous<'_>,
    ) -> Result<(), Error> {
        if !self.authorized() || self.deleted {
            return Err(Error::Work);
        }
        if !self.visible(task) || task.campaign != campaign.id {
            return Err(Error::Reference);
        }
        self.map_reference(campaign, post, previous)
    }

    /// Bind a reference without a companion task. The caller verifies the
    /// stored post key and supplies a current snapshot of the old binding.
    pub fn map_reference(
        &self,
        campaign: &Campaign<'_>,
        post: &Post<'_>,
        previous: Previous<'_>,
    ) -> Result<(), Error> {
        if !self.authorized() || self.deleted {
            return Err(Error::Work);
        }
        if !self.owns(campaign)
            || post.campaign != campaign.id
            || post.tenant != self.scope.tenant
            || post.cell != self.scope.cell
            || post.source != campaign.source.id
        {
            return Err(Error::Reference);
        }
        match (post.previous_work, previous) {
            (None, Previous::Unmapped) => Ok(()),
            (Some(id), Previous::Missing(key)) if valid_id(id) && id == key && id != self.id => {
                Ok(())
            }
            (Some(id), Previous::Found(old))
                if old.authorized()
                    && old.actor == self.actor
                    && old.id == id
                    && old.scope.tenant == self.scope.tenant
                    && old.scope.cell == self.scope.cell
                    && (id != self.id || old.scope == self.scope) =>
            {
                Ok(())
            }
            _ => Err(Error::PreviousWork),
        }
    }
}
