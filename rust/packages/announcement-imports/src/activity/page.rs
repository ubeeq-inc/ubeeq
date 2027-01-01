//! Only normalized activity fields can cross the reader boundary.
use super::{Invalid, display_url, valid_text};
use serde::{Deserialize, Serialize};
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Like,
    Reblog,
    Reply,
    Reaction,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReactionType {
    Normal,
    Burst,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Activity {
    pub id: String,
    pub kind: Kind,
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction_type: Option<ReactionType>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reaction {
    pub emoji: String,
    pub count: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reblogs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replies: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<Reaction>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Page {
    pub counts: Counts,
    pub items: Vec<Activity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

// Bound serialized bytes including escapes without allocating a second,
// potentially much larger, copy of a provider response.
struct Budget(usize);
impl std::io::Write for Budget {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(buf.len())
            .ok_or_else(|| std::io::Error::other("Activity page too large"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Page {
    pub(super) fn validate(&self, cursor: Option<&str>) -> Result<(), Invalid> {
        if self.items.len() > 500
            || self
                .counts
                .reactions
                .as_ref()
                .is_some_and(|r| r.len() > 500)
        {
            return Err(Invalid::TooLarge);
        }
        if let Some(next) = self.next_cursor.as_deref() {
            if Some(next) == cursor {
                return Err(Invalid::RepeatedCursor);
            }
            if !valid_text(next, 2048) {
                return Err(Invalid::Page);
            }
        }
        let c = &self.counts;
        if [c.total, c.likes, c.reblogs, c.replies]
            .into_iter()
            .flatten()
            .any(|v| v > MAX_SAFE)
            || c.reactions
                .iter()
                .flatten()
                .any(|r| r.count > MAX_SAFE || !valid_text(&r.emoji, 500))
        {
            return Err(Invalid::Page);
        }
        let mut seen = std::collections::HashSet::new();
        for item in &self.items {
            if !valid_text(&item.id, 2048)
                || !seen.insert(&item.id)
                || !valid_text(&item.author, 2048)
                || item
                    .author_id
                    .as_ref()
                    .is_some_and(|v| !valid_text(v, 2048))
                || item.url.as_deref().is_some_and(|v| !display_url(v))
                || item.emoji.as_ref().is_some_and(|v| !valid_text(v, 500))
                || item.at.as_ref().is_some_and(|v| !valid_text(v, 128))
                || item.text.as_ref().is_some_and(|v| v.len() > 1_048_576)
            {
                return Err(Invalid::Page);
            }
        }
        serde_json::to_writer(Budget(1_048_576), self).map_err(|_| Invalid::TooLarge)
    }
}
