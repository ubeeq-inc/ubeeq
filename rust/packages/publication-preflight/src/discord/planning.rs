//! Local layout validation and deterministic message packing. The host
//! supplies authorized channel facts and the actual size of each upload.
//! No credentials, object paths, jobs or remote requests are needed here.
use super::valid;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    Channel,
    Forum,
    ExistingThread,
    NewThread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    InvalidChannel,
    InvalidLayout,
    InvalidThread,
    BotRequired,
    InvalidTags,
    IntroductionTooLong,
    FileSize,
    Empty,
    TooManyMessages,
}

/// A verified destination. `tags` is None when the host cannot offer a
/// verified list. In that case it must revalidate any selected tags before
/// dispatch. A verified empty slice allows no tags.
pub struct Channel<'a> {
    pub id: &'a str,
    pub kind: u8,
    pub can_create_thread: bool,
    pub requires_tag: bool,
    pub tags: Option<&'a [&'a str]>,
}
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement<'a> {
    pub layout: Layout,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<&'a str>,
    pub tags: Vec<&'a str>,
}
impl Channel<'_> {
    /// A forum's implicit channel layout opens a post in that forum.
    /// Existing threads require a separate host check of the parent and
    /// visibility. A supplied thread must never be silently discarded.
    pub fn place<'a>(
        &self,
        requested: Layout,
        thread: Option<&'a str>,
        selected: impl IntoIterator<Item = &'a str>,
    ) -> Result<Placement<'a>, Problem> {
        if !valid(self.id) || !matches!(self.kind, 0 | 5 | 15) {
            return Err(Problem::InvalidChannel);
        }
        let layout = match (self.kind, requested) {
            (15, Layout::Channel | Layout::Forum) => Layout::Forum,
            (15, _) | (_, Layout::Forum) | (5, Layout::NewThread) => {
                return Err(Problem::InvalidLayout);
            }
            (_, Layout::NewThread) if !self.can_create_thread => return Err(Problem::BotRequired),
            (_, other) => other,
        };
        if !matches!((layout,thread),(Layout::ExistingThread,Some(id)) if valid(id)&&id!=self.id)
            && (thread.is_some() || layout == Layout::ExistingThread)
        {
            return Err(Problem::InvalidThread);
        }
        let mut tags = Vec::new();
        let mut seen = BTreeSet::new();
        for id in selected {
            if self.kind != 15 || !valid(id) || self.tags.is_some_and(|list| !list.contains(&id)) {
                return Err(Problem::InvalidTags);
            }
            if seen.insert(id) {
                if tags.len() == 5 {
                    return Err(Problem::InvalidTags);
                }
                tags.push(id)
            }
        }
        if self.requires_tag && tags.is_empty() {
            return Err(Problem::InvalidTags);
        }
        Ok(Placement {
            layout,
            thread_id: thread,
            tags,
        })
    }
}

/// Escape a heading the same way as the original message composer.
/// Mentions still need to be disabled at the transport boundary.
pub fn heading(title: &str) -> String {
    let mut result = String::from("**");
    let mut newline = false;
    for ch in title.chars() {
        if matches!(ch, '\r' | '\n') {
            if !newline {
                result.push(' ')
            }
            newline = true;
            continue;
        }
        newline = false;
        if matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '|') {
            result.push('\\')
        }
        result.push(ch)
    }
    result.push_str("**");
    result
}

pub enum Part<'a, T> {
    /// A distinct text block begins a new message. Empty blocks do nothing.
    Text(&'a str),
    /// Use the final upload length, including any image transformation.
    File { value: T, bytes: u64 },
}
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Message<T> {
    pub text: String,
    pub files: Vec<T>,
}
impl<T> Message<T> {
    fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            files: Vec::new(),
        }
    }
    fn finish(self, out: &mut Vec<Self>) -> Result<(), Problem> {
        if self.text.is_empty() && self.files.is_empty() {
            return Ok(());
        }
        if out.len() >= 200 {
            return Err(Problem::TooManyMessages);
        }
        out.push(self);
        Ok(())
    }
}
/// Preserve the reviewed sequence. The host supplies the file limit for
/// the selected account. The batch envelope is capped at 24 MiB and ten
/// files. Split at Unicode scalar boundaries, never at a UTF-8 byte offset.
pub fn pack<'a, T: 'a>(
    intro: &str,
    parts: impl IntoIterator<Item = Part<'a, T>>,
    file_limit: u64,
) -> Result<Vec<Message<T>>, Problem> {
    const BYTES: u64 = 24 * 1024 * 1024;
    const CHARS: usize = 1900;
    if intro.chars().nth(CHARS).is_some() {
        return Err(Problem::IntroductionTooLong);
    }
    let mut out = Vec::new();
    let mut current = Message::new(intro);
    let mut used = 0;
    for part in parts {
        match part {
            Part::Text(mut text) => {
                while !text.is_empty() {
                    current.finish(&mut out)?;
                    let (chunk, rest) = text.split_at(
                        text.char_indices()
                            .nth(CHARS)
                            .map_or(text.len(), |(offset, _)| offset),
                    );
                    current = Message::new(chunk);
                    text = rest;
                    used = 0;
                }
            }
            Part::File { value, bytes } => {
                if bytes == 0 || bytes > file_limit.min(BYTES) {
                    return Err(Problem::FileSize);
                }
                if current.files.len() >= 10 || bytes > BYTES - used {
                    current.finish(&mut out)?;
                    current = Message::new("");
                    used = 0;
                }
                current.files.push(value);
                used += bytes;
            }
        }
    }
    current.finish(&mut out)?;
    if out.is_empty() {
        return Err(Problem::Empty);
    }
    Ok(out)
}
