//! A host must persist the unsafe checkpoint *before* a move, then
//! persist the accepted continuation before issuing any further action.
//! A lost acknowledgement permits observation only.
use super::*;
use serde::Deserialize;
use std::collections::BTreeSet;

const INVALID: Error = problem(
    Kind::InvalidResponse,
    "DeviantArt returned incomplete gallery pagination.",
);
const STALE: Error = problem(
    Kind::ReconciliationRequired,
    "The saved gallery checkpoint does not match this reviewed order.",
);
const VERIFY: Error = problem(
    Kind::ReconciliationRequired,
    "Observe the outcome of the attempted gallery move before continuing.",
);
const MISSING: Error = problem(
    Kind::TemporarilyUnavailable,
    "Waiting for all selected publications to appear in this gallery.",
);
const MISMATCH: Error = problem(
    Kind::TemporarilyUnavailable,
    "DeviantArt has not yet returned the requested gallery order. Retrying ordering only.",
);
const LIMIT: usize = 50_000;
const MAX_CURSOR_BYTES: usize = 96 * 1024;
const MAX_CHECKPOINT_BYTES: usize = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Reading,
    Moving,
    Verifying,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    version: u8,
    phase: Phase,
    requested: Vec<String>,
    positions: Vec<i32>,
    target_positions: Vec<i32>,
    scan_position: usize,
    total: usize,
    observed_count: usize,
    expected_hash: String,
    observed_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    seen_cursors: Vec<String>,
    safe: bool,
    moves: usize,
    plan_moves: usize,
}

/// State for one bound job. Authenticate its envelope and recheck current
/// account, publication and gallery authority every time the host resumes.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct Checkpoint(Saved);

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Next {
    Read { cursor: Option<String> },
    Move { deviation: String, position: usize },
    Verified { moves: usize },
}

fn chain(before: &str, id: &str) -> String {
    digest(format!("{before}\0{}", id.to_lowercase()).as_bytes())
}
fn hash_valid(s: &str, n: usize) -> bool {
    if n == 0 {
        return s.is_empty();
    }
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn identifiers(ids: &[String]) -> bool {
    let mut actual = BTreeSet::new();
    (2..=500).contains(&ids.len())
        && ids
            .iter()
            .all(|v| id(v, 200) && actual.insert(v.to_lowercase()))
}
fn cursors(v: &Saved) -> bool {
    let mut seen = BTreeSet::new();
    v.seen_cursors.len() <= LIMIT
        && v.seen_cursors.last() == v.cursor.as_ref()
        && v.seen_cursors.iter().map(String::len).sum::<usize>() <= MAX_CURSOR_BYTES
        && v.seen_cursors.iter().all(|s| id(s, 1024) && seen.insert(s))
}

impl Saved {
    fn valid(&self, ids: &[String]) -> bool {
        let n = ids.len();
        if self.version != 2
            || self.requested != ids
            || !identifiers(ids)
            || self.positions.len() != n
            || self.total > LIMIT
            || self.observed_count > self.total
            || self.scan_position > self.total
            || self.plan_moves > n * 3
            || self.moves != self.plan_moves
            || !hash_valid(&self.expected_hash, self.total)
            || !hash_valid(&self.observed_hash, self.observed_count)
            || !cursors(self)
        {
            return false;
        }
        let mut known = BTreeSet::new();
        if !self
            .positions
            .iter()
            .all(|&v| v == -1 || v >= 0 && (v as usize) < self.total && known.insert(v))
        {
            return false;
        }
        if self.phase == Phase::Reading {
            return self.safe
                && self.moves == 0
                && self.scan_position == 0
                && self.observed_count == 0
                && self.target_positions.is_empty()
                && known.len() < n
                && (self.total == 0 || self.cursor.is_some());
        }
        if known.len() != n
            || self.target_positions.len() != n
            || self
                .target_positions
                .iter()
                .any(|&v| v < 0 || v as usize >= self.total)
            || !self.target_positions.windows(2).all(|v| v[0] < v[1])
            || known.first() < self.target_positions.first()
            || known.last() > self.target_positions.last()
        {
            return false;
        }
        if self
            .positions
            .iter()
            .zip(&self.target_positions)
            .any(|(&actual, &target)| {
                actual != target
                    && ((actual as usize) < self.scan_position
                        || (target as usize) < self.scan_position)
            })
        {
            return false;
        }
        match self.phase {
            Phase::Moving => {
                self.cursor.is_none()
                    && self.observed_count == 0
                    && (self.safe
                        || self
                            .movement()
                            .is_ok_and(|(i, to)| self.positions[i] as usize != to))
                    && (self.plan_moves != 0
                        || known.into_iter().eq(self.target_positions.iter().copied()))
            }
            Phase::Verifying => {
                self.scan_position == self.total
                    && self.positions == self.target_positions
                    && (self.observed_count == 0
                        || self.cursor.is_some()
                        || self.observed_count == self.total)
                    && if self.observed_count == self.total {
                        self.cursor.is_none() && self.expected_hash == self.observed_hash
                    } else {
                        true
                    }
            }
            Phase::Reading => false,
        }
    }
    fn advance(&mut self) {
        while self.scan_position < self.total {
            let at = self.scan_position as i32;
            let desired = self.target_positions.binary_search(&at).ok();
            let actual = self.positions.iter().position(|&p| p == at);
            if desired != actual {
                return;
            }
            self.scan_position += 1;
        }
        self.phase = Phase::Verifying;
    }
    fn movement(&self) -> Result<(usize, usize)> {
        if self.phase != Phase::Moving
            || self.scan_position >= self.total
            || self.plan_moves >= self.requested.len() * 3
        {
            return Err(STALE);
        }
        let at = self.scan_position as i32;
        if let Ok(index) = self.target_positions.binary_search(&at) {
            return Ok((index, self.scan_position));
        }
        let index = self.positions.iter().position(|&p| p == at).ok_or(STALE)?;
        // A selected member is in an unselected slot. Simply moving it
        // to its target can cycle among other selected members in a dense
        // prefix. Cross at least the number of unselected members that
        // should precede it. Other moves cannot undo that relative order.
        // Each member needs at most one such shift and one final placement.
        let target = self.target_positions[index] as usize;
        let mut boundary = target.checked_sub(index + 1).ok_or(STALE)?;
        let mut locations = self.positions.clone();
        locations.sort_unstable();
        for position in locations {
            if position as usize > boundary {
                break;
            }
            boundary += 1;
        }
        let destination = target.max(boundary);
        if destination <= self.scan_position
            || destination > *self.target_positions.last().ok_or(STALE)? as usize
        {
            return Err(STALE);
        }
        Ok((index, destination))
    }
}

impl Checkpoint {
    pub fn start(requested: Vec<String>) -> Result<Self> {
        if !identifiers(&requested) {
            return Err(problem(
                Kind::PreflightBlocked,
                "Choose two to 500 distinct gallery members.",
            ));
        }
        let n = requested.len();
        Self(Saved {
            version: 2,
            phase: Phase::Reading,
            requested,
            positions: vec![-1; n],
            target_positions: vec![],
            scan_position: 0,
            total: 0,
            observed_count: 0,
            expected_hash: String::new(),
            observed_hash: String::new(),
            cursor: None,
            seen_cursors: vec![],
            safe: true,
            moves: 0,
            plan_moves: 0,
        })
        .bounded()
    }
    fn bounded(self) -> Result<Self> {
        if serde_json::to_vec(&self).map_err(|_| INVALID)?.len() > MAX_CHECKPOINT_BYTES {
            return Err(INVALID);
        }
        Ok(self)
    }
    /// An interrupted move switches to read-only verification. Even a
    /// different valid ordering cannot authorize replay of the move.
    pub fn resume(value: &Value, requested: &[String]) -> Result<Self> {
        let bytes = serde_json::to_vec(value).map_err(|_| STALE)?;
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(STALE);
        }
        let mut cp: Saved = serde_json::from_slice(&bytes).map_err(|_| STALE)?;
        if !cp.valid(requested) {
            return Err(STALE);
        }
        if cp.phase == Phase::Moving {
            if cp.safe {
                cp.advance()
            } else {
                cp.phase = Phase::Verifying;
                cp.positions.clone_from(&cp.target_positions);
                cp.scan_position = cp.total;
            }
        }
        Ok(Self(cp))
    }
    pub(super) fn expected_offset(&self) -> Result<usize> {
        match self.0.phase {
            Phase::Reading => Ok(self.0.total),
            Phase::Verifying if self.0.observed_count < self.0.total => Ok(self.0.observed_count),
            _ => Err(STALE),
        }
    }
    pub fn next_action(&self) -> Result<Next> {
        let s = &self.0;
        match s.phase {
            Phase::Verifying if s.observed_count == s.total => {
                Ok(Next::Verified { moves: s.moves })
            }
            Phase::Reading | Phase::Verifying => Ok(Next::Read {
                cursor: s.cursor.clone(),
            }),
            Phase::Moving => {
                if !s.safe {
                    return Err(VERIFY);
                }
                let (i, position) = s.movement()?;
                Ok(Next::Move {
                    deviation: s.requested[i].clone(),
                    position,
                })
            }
        }
    }

    /// Apply a complete, authenticated, fresh gallery page for the cursor
    /// given by next_action. An error never produces a writable continuation.
    pub fn page(mut self, items: &[String], next: Option<String>) -> Result<Self> {
        let s = &mut self.0;
        if s.phase == Phase::Moving
            || s.phase == Phase::Verifying && s.observed_count >= s.total
            || items.len() > LIMIT
            || next
                .as_ref()
                .is_some_and(|v| !id(v, 1024) || s.seen_cursors.contains(v))
        {
            return Err(INVALID);
        }
        let indexes: std::collections::BTreeMap<_, _> = s
            .requested
            .iter()
            .enumerate()
            .map(|(i, id)| (id.to_lowercase(), i))
            .collect();
        let mut selected = s.positions.iter().filter(|&&n| n >= 0).count();
        for member in items {
            if !id(member, 200) {
                return Err(INVALID);
            }
            if s.phase == Phase::Reading {
                if s.total >= LIMIT {
                    return Err(INVALID);
                }
                let expected = match indexes.get(&member.to_lowercase()) {
                    Some(&index) => {
                        if s.positions[index] >= 0 {
                            return Err(problem(
                                Kind::InvalidResponse,
                                "DeviantArt repeated a selected gallery member.",
                            ));
                        }
                        s.positions[index] = s.total as i32;
                        selected += 1;
                        &s.requested[selected - 1]
                    }
                    None => member,
                };
                s.expected_hash = chain(&s.expected_hash, expected);
                s.total += 1;
            } else {
                if s.observed_count >= s.total {
                    return Err(if s.safe { MISMATCH } else { VERIFY });
                }
                s.observed_hash = chain(&s.observed_hash, member);
                s.observed_count += 1;
            }
        }
        let complete = match s.phase {
            Phase::Reading => selected == s.requested.len(),
            Phase::Verifying => s.observed_count == s.total,
            Phase::Moving => false,
        };
        if !complete {
            let Some(cursor) = next else {
                return Err(if s.phase == Phase::Reading {
                    MISSING
                } else if s.safe {
                    MISMATCH
                } else {
                    VERIFY
                });
            };
            s.seen_cursors.push(cursor.clone());
            s.cursor = Some(cursor);
            if s.seen_cursors.len() > LIMIT
                || s.seen_cursors.iter().map(String::len).sum::<usize>() > MAX_CURSOR_BYTES
            {
                return Err(INVALID);
            }
        } else {
            s.cursor = None;
            s.seen_cursors.clear();
            if s.phase == Phase::Verifying {
                if s.observed_hash != s.expected_hash {
                    return Err(if s.safe { MISMATCH } else { VERIFY });
                }
            } else {
                s.target_positions.clone_from(&s.positions);
                s.target_positions.sort_unstable();
                s.phase = Phase::Moving;
                s.advance();
            }
        }
        self.bounded()
    }

    /// Persist the returned attempt under the current lease *before* sending
    /// exactly the indicated move. If persistence is ambiguous, do not send.
    pub fn begin_move(mut self) -> Result<Attempt> {
        if !self.0.safe {
            return Err(VERIFY);
        }
        self.0.movement()?;
        self.0.safe = false;
        self.bounded().map(|cp| Attempt(cp.0))
    }
}

/// Serialized form is the unsafe version-two checkpoint. Only a confirmed
/// provider acceptance of this exact request may advance the positions.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Attempt(Saved);
impl Attempt {
    pub fn movement(&self) -> Result<(&str, usize)> {
        let (i, to) = self.0.movement()?;
        Ok((&self.0.requested[i], to))
    }
    pub fn accepted(mut self) -> Result<Checkpoint> {
        let (i, to) = self.0.movement()?;
        let to = to as i32;
        let s = &mut self.0;
        let from = s.positions[i];
        if from == to {
            return Err(STALE);
        }
        for (j, p) in s.positions.iter_mut().enumerate() {
            if j == i {
                *p = to
            } else if from < to && *p > from && *p <= to {
                *p -= 1
            } else if from > to && *p >= to && *p < from {
                *p += 1
            }
        }
        s.moves += 1;
        s.plan_moves += 1;
        s.safe = true;
        s.advance();
        Checkpoint(self.0).bounded()
    }
}
