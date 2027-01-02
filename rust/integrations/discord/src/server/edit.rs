//! Prepare a specific guild channel change without sending it. Persist and
//! fence the reviewed command in the host before consuming a prepared change.
//! No method retries a write or uses a caller-supplied URL.

use super::*;
use serde_json::json;
mod access;
mod delivery;
pub use delivery::DeliveryError;

/// A host must select visibility on create. Omitting it on edit leaves
/// existing channel overrides untouched.
#[derive(Clone, Copy)]
pub enum Visibility<'a> {
    ServerDefault,
    /// Explicit roles allowed to see the channel. Empty means the bot and
    /// members with administrative access only.
    Restricted(&'a [String]),
}

#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Voice,
    Forum,
}
impl Kind {
    fn code(self) -> u8 {
        match self {
            Self::Text => 0,
            Self::Voice => 2,
            Self::Forum => 15,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReviewError {
    Invalid,
    Changed,
    Read(Error),
}
impl From<Error> for ReviewError {
    fn from(e: Error) -> Self {
        Self::Read(e)
    }
}

enum Target {
    Create {
        topic: Option<String>,
    },
    Edit {
        channel: String,
        previous_name: String,
        previous_overwrites: Vec<Overwrite>,
    },
    Remove {
        channel: String,
    },
}

/// A one-use request bound to this verified client. This is never a
/// substitute for the host's durable, idempotent operation.
#[must_use]
pub struct Prepared<'a> {
    transport: &'a Transport<'a>,
    guild: String,
    target: Target,
    kind: u8,
    name: Option<String>,
    overwrites: Option<Vec<Overwrite>>,
}
fn validate_name(name: &str, token: &str) -> Result<(), ReviewError> {
    if name.trim() != name || !label(name, token) || name.encode_utf16().count() > 100 {
        return Err(ReviewError::Invalid);
    }
    Ok(())
}

impl Directory<'_> {
    /// Check the guild and any selected roles while the host still has
    /// the opportunity to reject or reauthorize a reviewed change.
    pub async fn prepare_create(
        &self,
        guild: &str,
        name: &str,
        kind: Kind,
        topic: Option<&str>,
        visibility: Visibility<'_>,
    ) -> Result<Prepared<'_>, ReviewError> {
        validate_name(name, self.transport.token)?;
        if !snowflake(guild)
            || guild.contains(self.transport.token)
            || topic.is_some_and(|s| {
                matches!(kind, Kind::Voice)
                    || s.trim().is_empty()
                    || s.encode_utf16().count() > 1024
                    || s.contains(self.transport.token)
                    || s.to_ascii_lowercase().contains("/webhooks/")
                    || s.chars()
                        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            })
        {
            return Err(ReviewError::Invalid);
        }
        self.guild(guild).await?;
        let overwrites = self.visibility(guild, visibility, &[]).await?;
        Ok(Prepared {
            transport: &self.transport,
            guild: guild.into(),
            kind: kind.code(),
            name: Some(name.into()),
            target: Target::Create {
                topic: topic.map(String::from),
            },
            overwrites: Some(overwrites),
        })
    }

    async fn unchanged(&self, reviewed: &Channel) -> Result<(), ReviewError> {
        let target = &reviewed.channel;
        if !reviewed.overwrites_observed
            || !matches!(target.kind, 0 | 2 | 5 | 15)
            || !snowflake(&target.guild_id)
            || !snowflake(&target.id)
            || target.guild_id.contains(self.transport.token)
            || target.id.contains(self.transport.token)
        {
            return Err(ReviewError::Invalid);
        }
        let latest = self.channel(&target.guild_id, &target.id).await?;
        if !access::same(&latest.overwrites, &reviewed.overwrites)
            || !latest.overwrites_observed
            || latest.channel != *target
            || latest.flags != reviewed.flags
        {
            return Err(ReviewError::Changed);
        }
        Ok(())
    }

    /// A current read must match the reviewed identity, metadata and grants.
    /// Changing only the name sends no permission overwrites.
    pub async fn prepare_update(
        &self,
        reviewed: &Channel,
        name: Option<&str>,
        visibility: Option<Visibility<'_>>,
    ) -> Result<Prepared<'_>, ReviewError> {
        if let Some(name) = name {
            validate_name(name, self.transport.token)?;
        } else if visibility.is_none() {
            return Err(ReviewError::Invalid);
        }
        self.unchanged(reviewed).await?;
        let target = &reviewed.channel;
        let overwrites = match visibility {
            Some(choice) => Some(
                self.visibility(&target.guild_id, choice, &reviewed.overwrites)
                    .await?,
            ),
            None => None,
        };
        Ok(Prepared {
            transport: &self.transport,
            guild: target.guild_id.clone(),
            kind: target.kind,
            name: name.map(String::from),
            target: Target::Edit {
                channel: target.id.clone(),
                previous_name: target.name.clone(),
                previous_overwrites: reviewed.overwrites.clone(),
            },
            overwrites,
        })
    }

    /// The host must collect explicit removal approval for this exact channel.
    pub async fn prepare_delete(&self, reviewed: &Channel) -> Result<Prepared<'_>, ReviewError> {
        self.unchanged(reviewed).await?;
        let target = &reviewed.channel;
        Ok(Prepared {
            transport: &self.transport,
            guild: target.guild_id.clone(),
            kind: target.kind,
            name: None,
            target: Target::Remove {
                channel: target.id.clone(),
            },
            overwrites: None,
        })
    }
}
