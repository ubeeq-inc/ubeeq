use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct ForumTag {
    pub id: String,
    pub name: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: String,
    pub guild_id: String,
    pub name: String,
    /// The host chooses which channel types are supported for each operation.
    pub kind: u8,
    pub requires_tag: bool,
    pub tags: Vec<ForumTag>,
}

impl Inspector {
    /// A separate bot lookup is optional. It cannot change the reviewed target.
    pub async fn channel(&self, identity: &Identity, bot_token: &str) -> Result<Channel, Error> {
        if !snowflake(&identity.channel_id) {
            return Err(Error::WrongDestination);
        }
        if bot_token.is_empty() || bot_token.bytes().any(|b| !b.is_ascii_graphic()) {
            return Err(Error::InvalidCredential);
        }
        let mut auth = HeaderValue::from_str(&format!("Bot {bot_token}"))
            .map_err(|_| Error::InvalidCredential)?;
        auth.set_sensitive(true);
        let request = self
            .client
            .get(format!("{}/channels/{}", self.base, identity.channel_id))
            .header("authorization", auth);
        let body = Self::read(request).await?;
        Channel::project(&body, identity, bot_token)
    }
}

impl Channel {
    pub(super) fn project(row: &Value, identity: &Identity, secret: &str) -> Result<Self, Error> {
        Self::observed(
            row,
            &identity.channel_id,
            identity.guild_id.as_deref(),
            secret,
        )
    }

    pub(crate) fn observed(
        row: &Value,
        channel_id: &str,
        guild_id: Option<&str>,
        secret: &str,
    ) -> Result<Self, Error> {
        let guild = row["guild_id"]
            .as_str()
            .filter(|s| snowflake(s))
            .ok_or(Error::InvalidResponse)?;
        if row["id"] != channel_id || guild_id.is_some_and(|g| g != guild) {
            return Err(Error::WrongDestination);
        }
        let kind = row["type"]
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .ok_or(Error::InvalidResponse)?;
        let name = row["name"]
            .as_str()
            .filter(|s| label(s, secret))
            .ok_or(Error::InvalidResponse)?;
        let flags = match row.get("flags") {
            Some(v) => v.as_u64().ok_or(Error::InvalidResponse)?,
            None => 0,
        };
        let mut tags = vec![];
        let mut seen = std::collections::BTreeSet::new();
        if let Some(items) = row.get("available_tags") {
            for tag in items.as_array().ok_or(Error::InvalidResponse)? {
                let id = tag["id"]
                    .as_str()
                    .filter(|s| snowflake(s))
                    .ok_or(Error::InvalidResponse)?;
                let name = tag["name"]
                    .as_str()
                    .filter(|s| label(s, secret))
                    .ok_or(Error::InvalidResponse)?;
                if !seen.insert(id) {
                    return Err(Error::InvalidResponse);
                }
                tags.push(ForumTag {
                    id: id.into(),
                    name: name.into(),
                });
            }
        }
        Ok(Self {
            id: channel_id.to_owned(),
            guild_id: guild.to_owned(),
            kind,
            name: name.to_owned(),
            requires_tag: flags & 16 != 0,
            tags,
        })
    }
}
