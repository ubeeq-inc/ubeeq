//! Bounds and preconditions for reviewed, paged mutations.
//!
//! Storage and authorization are host responsibilities. Persist the exact
//! selected snapshots before returning a review. Never rebuild the selection
//! from a live query when applying it.
#![forbid(unsafe_code)]
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLayout,
    InvalidReview,
    InvalidTarget,
    DuplicateTarget,
    WrongScope,
    Expired,
    InvalidOffset,
    WrongChunk,
}

/// A host must derive this from its verified identity and data placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope<'a> {
    pub tenant: &'a str,
    pub cell: &'a str,
    pub creator: &'a str,
    pub actor: &'a str,
}

fn present(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

impl Scope<'_> {
    pub fn validate(self) -> Result<(), Error> {
        if [self.tenant, self.cell, self.creator, self.actor]
            .into_iter()
            .all(present)
        {
            Ok(())
        } else {
            Err(Error::WrongScope)
        }
    }
}

/// A stable target revision including transitions that may not increment
/// the primary revision. Timestamp representations are compared exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot<'a> {
    pub id: &'a str,
    pub revision: u64,
    pub updated_at: &'a str,
    pub archived_at: Option<&'a str>,
}

impl Snapshot<'_> {
    fn valid(&self) -> bool {
        present(self.id) && present(self.updated_at) && self.archived_at.is_none_or(present)
    }
    /// Use the same evidence in the conditional write to close read/write races.
    pub fn matches(&self, current: &Snapshot<'_>) -> bool {
        self.valid() && self == current
    }
}

/// The durable header. The command and review identifier belong to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Review<'a> {
    pub scope: Scope<'a>,
    pub id: &'a str,
    pub command: &'a str,
    pub expires_at_ms: i64,
    pub selected: usize,
    pub eligible: usize,
    pub chunks: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    maximum: usize,
    chunk: usize,
    step: usize,
}

fn unique(targets: &[Snapshot<'_>]) -> Result<(), Error> {
    let mut ids = HashSet::new();
    for row in targets {
        if !row.valid() {
            return Err(Error::InvalidTarget);
        }
        if !ids.insert(row.id) {
            return Err(Error::DuplicateTarget);
        }
    }
    Ok(())
}

impl Layout {
    /// A single request never has to read across two storage chunks.
    pub fn new(maximum: usize, chunk: usize, step: usize) -> Result<Self, Error> {
        if maximum == 0 || chunk == 0 || step == 0 || !chunk.is_multiple_of(step) {
            return Err(Error::InvalidLayout);
        }
        Ok(Self {
            maximum,
            chunk,
            step,
        })
    }

    /// Validate the complete ordered selection before any header becomes
    /// visible. Excluded candidates count toward the selection limit.
    pub fn prepare<'a>(
        self,
        scope: Scope<'a>,
        id: &'a str,
        command: &'a str,
        expires_at_ms: i64,
        selected: usize,
        eligible: &[Snapshot<'_>],
    ) -> Result<Review<'a>, Error> {
        scope.validate()?;
        if !present(id)
            || !present(command)
            || expires_at_ms <= 0
            || selected > self.maximum
            || eligible.len() > selected
        {
            return Err(Error::InvalidReview);
        }
        unique(eligible)?;
        Ok(Review {
            scope,
            id,
            command,
            expires_at_ms,
            selected,
            eligible: eligible.len(),
            chunks: eligible.len().div_ceil(self.chunk),
        })
    }

    /// Revalidate an untrusted durable header and a request against the
    /// current actor, exact review identity, server time and requested offset.
    pub fn window<'a>(
        self,
        stored: Review<'a>,
        scope: Scope<'_>,
        id: &str,
        now_ms: i64,
        offset: usize,
    ) -> Result<Window<'a>, Error> {
        scope.validate()?;
        if stored.scope != scope || stored.id != id {
            return Err(Error::WrongScope);
        }
        if !present(id)
            || !present(stored.command)
            || stored.selected > self.maximum
            || stored.eligible > stored.selected
            || stored.chunks != stored.eligible.div_ceil(self.chunk)
            || now_ms < 0
        {
            return Err(Error::InvalidReview);
        }
        if stored.expires_at_ms <= now_ms {
            return Err(Error::Expired);
        }
        if offset >= stored.eligible || !offset.is_multiple_of(self.step) {
            return Err(Error::InvalidOffset);
        }
        let chunk_index = offset / self.chunk;
        let first = offset % self.chunk;
        let expected = (stored.eligible - chunk_index * self.chunk).min(self.chunk);
        let len = (stored.eligible - offset).min(self.step);
        Ok(Window {
            review: stored,
            chunk_index,
            expected,
            first,
            len,
            offset,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window<'a> {
    review: Review<'a>,
    chunk_index: usize,
    expected: usize,
    first: usize,
    len: usize,
    offset: usize,
}

impl Window<'_> {
    pub fn chunk_index(self) -> usize {
        self.chunk_index
    }
    pub fn next_offset(self) -> Option<usize> {
        let end = self.offset + self.len;
        (end < self.review.eligible).then_some(end)
    }
    /// Source the header and index from the stored chunk binding. Reject
    /// truncated, oversized, duplicate, foreign and substituted chunks.
    pub fn targets<'s, 'r>(
        self,
        binding: Review<'_>,
        chunk_index: usize,
        targets: &'s [Snapshot<'r>],
    ) -> Result<&'s [Snapshot<'r>], Error> {
        if binding != self.review
            || chunk_index != self.chunk_index
            || targets.len() != self.expected
        {
            return Err(Error::WrongChunk);
        }
        unique(targets)?;
        Ok(&targets[self.first..self.first + self.len])
    }
}
