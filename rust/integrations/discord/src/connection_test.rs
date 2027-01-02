//! Synthetic connection checks for text channels, announcement channels and
//! forums. Hosts own access, the attempt journal and the transport.
use crate::webhook::snowflake;
use serde_json::{Value, json};
mod messages;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Rich,
    Gallery,
    Promotion,
    SeparateWorks,
}
impl Format {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "text" => Self::Text,
            "rich" => Self::Rich,
            "four_images" => Self::Gallery,
            "promotional" => Self::Promotion,
            "four_works" => Self::SeparateWorks,
            _ => return None,
        })
    }
    pub fn message_count(self) -> usize {
        if self == Self::SeparateWorks { 4 } else { 1 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub message: String,
    pub thread: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidTarget,
    InvalidLabel,
    InvalidHistory,
    Unconfirmed,
}

pub struct Plan<'a> {
    channel: &'a str,
    forum: bool,
    format: Format,
    app: &'a str,
    tag: &'a str,
}

pub struct Batch {
    pub payload: Value,
    pub images: Vec<Sample>,
    pub open_forum: Option<String>,
    pub thread: Option<String>,
}

pub struct Sample {
    pub filename: String,
    pub color: [u8; 3],
    pub label: String,
}

impl<'a> Plan<'a> {
    pub fn new(
        channel: &'a str,
        channel_type: u64,
        format: Format,
        app: &'a str,
        tag: &'a str,
    ) -> Result<Self, Error> {
        if !snowflake(channel) || !matches!(channel_type, 0 | 5 | 15) {
            return Err(Error::InvalidTarget);
        }
        if app.trim() != app
            || app.is_empty()
            || app.chars().count() > 50
            || app
                .chars()
                .any(|c| c.is_control() || matches!(c, '@' | '<' | '>' | '[' | ']' | '\u{202e}'))
            || !(2..=50).contains(&tag.len())
            || !tag.starts_with('#')
            || !tag[1..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(Error::InvalidLabel);
        }
        Ok(Self {
            channel,
            forum: channel_type == 15,
            format,
            app,
            tag,
        })
    }
    fn history(&self, confirmed: &[Receipt]) -> Result<(), Error> {
        if confirmed.len() > self.format.message_count() {
            return Err(Error::InvalidHistory);
        }
        let mut messages = std::collections::BTreeSet::new();
        for step in confirmed {
            if !snowflake(&step.message)
                || !messages.insert(&step.message)
                || (self.forum
                    && step
                        .thread
                        .as_deref()
                        .is_none_or(|id| !snowflake(id) || id == self.channel))
                || (!self.forum && step.thread.is_some())
                || step.thread != confirmed[0].thread
            {
                return Err(Error::InvalidHistory);
            }
        }
        Ok(())
    }

    /// Supply only the contiguous, durably confirmed prefix. The caller must
    /// check for outstanding attempts before starting another write.
    pub fn next(&self, confirmed: &[Receipt]) -> Result<Option<Batch>, Error> {
        self.history(confirmed)?;
        if confirmed.len() == self.format.message_count() {
            return Ok(None);
        }
        Ok(Some(self.batch(
            confirmed.len(),
            confirmed.first().and_then(|r| r.thread.clone()),
        )))
    }

    /// Check the normalized message after unwrapping a forum response.
    /// A mismatched receipt is an uncertain write, including on HTTP success.
    pub fn observe(
        &self,
        confirmed: &[Receipt],
        message: &Value,
        created_thread: Option<&str>,
    ) -> Result<Receipt, Error> {
        self.history(confirmed)?;
        if confirmed.len() == self.format.message_count() {
            return Err(Error::InvalidHistory);
        }
        let thread = if self.forum && confirmed.is_empty() {
            Some(
                created_thread
                    .filter(|id| snowflake(id) && *id != self.channel)
                    .ok_or(Error::Unconfirmed)?
                    .to_owned(),
            )
        } else {
            if created_thread.is_some() {
                return Err(Error::Unconfirmed);
            }
            confirmed.first().and_then(|r| r.thread.clone())
        };
        if message["channel_id"] != thread.as_deref().unwrap_or(self.channel) {
            return Err(Error::Unconfirmed);
        }
        let id = message["id"]
            .as_str()
            .filter(|id| snowflake(id) && !confirmed.iter().any(|p| p.message == *id))
            .ok_or(Error::Unconfirmed)?;
        Ok(Receipt {
            message: id.to_owned(),
            thread,
        })
    }

    pub fn result(&self, confirmed: &[Receipt], guild: Option<&str>) -> Result<Value, Error> {
        self.history(confirmed)?;
        if confirmed.len() != self.format.message_count() {
            return Err(Error::InvalidHistory);
        }
        let first = &confirmed[0];
        let mut result =
            json!({"ok":true,"messageId":first.message,"messageCount":confirmed.len()});
        if matches!(self.format, Format::Gallery | Format::SeparateWorks) {
            result["workCount"] = 4.into()
        }
        if let Some(guild) = guild.filter(|v| snowflake(v)) {
            result["remoteUrl"] = json!(match &first.thread {
                Some(thread) => format!("https://discord.com/channels/{guild}/{thread}"),
                None => format!(
                    "https://discord.com/channels/{guild}/{}/{}",
                    self.channel, first.message
                ),
            });
        }
        Ok(result)
    }
}
