//! Check a durable Discord publication journal before continuing it.
//! Confirmed messages form an immutable prefix. No transport or storage.
pub mod planning;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Target<'a> {
    pub channel_id: &'a str,
    pub guild_id: Option<&'a str>,
}

/// Leave the journal untouched and reconcile the remote state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReviewRequired;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    status: String,
    attempt_count: u64,
    error_code: Option<String>,
    remote_message_id: Option<String>,
    sent_at: Option<String>,
    discord_publication: Publication,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication {
    thread_id: Option<String>,
    guild_id: Option<String>,
    layout: Option<String>,
    batches: Vec<Batch>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    status: String,
    attempts: Option<u64>,
    message_id: Option<String>,
    remote_snapshot: Option<Snapshot>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    id: String,
    channel_id: Option<String>,
}

fn valid(id: &str) -> bool {
    (15..=22).contains(&id.len()) && id.bytes().all(|v| v.is_ascii_digit())
}

impl Journal {
    /// Return the half-open range of unconfirmed, unclaimed messages.
    /// A failed delivery requires a new approval. A scheduled retry still
    /// requires its due time. This does not clear either condition.
    pub fn remaining(&self, target: Option<Target<'_>>) -> Result<Range<usize>, ReviewRequired> {
        let post = &self.discord_publication;
        let batches = &post.batches;
        let thread = post.thread_id.as_deref();
        let guild = post.guild_id.as_deref();
        if !(1..=200).contains(&batches.len())
            || self.sent_at.is_some()
            || [thread, guild].into_iter().flatten().any(|s| !valid(s))
            || !matches!(
                (self.status.as_str(), self.error_code.as_deref()),
                ("queued", None)
                    | ("retry_scheduled", Some("RATE_LIMITED"))
                    | ("failed", Some("PUBLICATION_BLOCKED"))
            )
        {
            return Err(ReviewRequired);
        }
        if let Some(t) = target
            && (!valid(t.channel_id)
                || t.guild_id.is_some_and(|id| !valid(id))
                || (guild.is_some() && guild != t.guild_id)
                || thread == Some(t.channel_id))
        {
            return Err(ReviewRequired);
        }
        let mut channel = thread.or(target.map(|t| t.channel_id));
        let mut count = 0;
        let mut attempts = 0u64;
        let mut receipts = BTreeSet::new();
        for (index, batch) in batches.iter().enumerate() {
            let tries = batch.attempts.unwrap_or(0);
            attempts = attempts.checked_add(tries).ok_or(ReviewRequired)?;
            match batch.status.as_str() {
                "sent" if count == index => {
                    let id = batch
                        .message_id
                        .as_deref()
                        .filter(|v| valid(v))
                        .ok_or(ReviewRequired)?;
                    if tries == 0 || !receipts.insert(id) {
                        return Err(ReviewRequired);
                    }
                    if let Some(snapshot) = &batch.remote_snapshot {
                        if snapshot.id != id {
                            return Err(ReviewRequired);
                        }
                        if let Some(room) = snapshot.channel_id.as_deref() {
                            if !valid(room) || channel.is_some_and(|v| v != room) {
                                return Err(ReviewRequired);
                            }
                            channel = Some(room);
                        }
                    }
                    count += 1;
                }
                "queued"
                    if batch.message_id.is_none()
                        && batch.remote_snapshot.is_none()
                        && (tries == 0 || (index == count && self.status != "queued")) => {}
                _ => return Err(ReviewRequired),
            }
        }
        let first = if count == 0 {
            None
        } else {
            thread.or(batches[0].message_id.as_deref())
        };
        let layout_ok = match post.layout.as_deref() {
            None => true,
            Some("channel") => thread.is_none(),
            Some("existing_thread") => thread.is_some(),
            Some("forum" | "new_thread") => count == 0 || thread.is_some(),
            _ => false,
        };
        if !layout_ok
            || attempts > self.attempt_count
            || count == batches.len()
            || first != self.remote_message_id.as_deref()
            || (self.status == "retry_scheduled" && batches[count].attempts.unwrap_or(0) == 0)
        {
            return Err(ReviewRequired);
        }
        Ok(count..batches.len())
    }
}
