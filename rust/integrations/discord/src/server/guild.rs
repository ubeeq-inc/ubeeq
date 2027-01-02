use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub managed: bool,
    pub permissions: u128,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Overwrite {
    pub id: String,
    /// True for a member overwrite and false for a role.
    pub member: bool,
    pub allow: u128,
    pub deny: u128,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Channel {
    pub channel: webhook::Channel,
    pub overwrites: Vec<Overwrite>,
    pub flags: u64,
    pub overwrites_observed: bool,
}

pub(super) fn roles(body: &Value, secret: &str) -> Result<Vec<Role>, Error> {
    let mut seen = BTreeSet::new();
    let rows = body.as_array().ok_or(Error::InvalidResponse)?;
    rows.iter()
        .map(|v| {
            let id = parse::id(v)?;
            if !seen.insert(id) || id.contains(secret) {
                return Err(Error::InvalidResponse);
            }
            Ok(Role {
                id: id.to_owned(),
                name: parse::name(&v["name"], secret)?,
                managed: v["managed"].as_bool().ok_or(Error::InvalidResponse)?,
                permissions: parse::bits(&v["permissions"])?,
            })
        })
        .collect()
}

impl Channel {
    pub(super) fn read(row: &Value, guild: &str, id: &str, secret: &str) -> Result<Self, Error> {
        let channel = webhook::Channel::observed(row, id, Some(guild), secret)?;
        let flags = row["flags"].as_u64().unwrap_or(0);
        let mut overwrites = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(field) = row.get("permission_overwrites") {
            for v in field
                .as_array()
                .filter(|rows| rows.len() <= 100)
                .ok_or(Error::InvalidResponse)?
            {
                let member = match v["type"].as_u64() {
                    Some(0) => false,
                    Some(1) => true,
                    _ => return Err(Error::InvalidResponse),
                };
                let target = parse::id(v)?;
                if (member && target == guild)
                    || !seen.insert((target, member))
                    || target.contains(secret)
                {
                    return Err(Error::InvalidResponse);
                }
                let allow = parse::bits(&v["allow"])?;
                let deny = parse::bits(&v["deny"])?;
                if allow & deny != 0 {
                    return Err(Error::InvalidResponse);
                }
                overwrites.push(Overwrite {
                    id: target.into(),
                    member,
                    allow,
                    deny,
                });
            }
        }
        Ok(Self {
            channel,
            overwrites,
            flags,
            overwrites_observed: row.get("permission_overwrites").is_some(),
        })
    }
}
pub(super) fn channels(mut body: Value, guild: &str, secret: &str) -> Result<Vec<Channel>, Error> {
    let rows = body.as_array_mut().ok_or(Error::InvalidResponse)?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for row in rows {
        // The guild collection endpoint can omit guild_id. An explicit
        // conflicting guild is never inherited or silently discarded.
        if !row.is_object() {
            return Err(Error::InvalidResponse);
        }
        if row.get("guild_id").is_none() {
            row["guild_id"] = Value::String(guild.into())
        }
        if row["guild_id"] != guild {
            return Err(Error::WrongDestination);
        }
        let id = parse::id(row)?;
        if !seen.insert(id.to_owned()) || id.contains(secret) {
            return Err(Error::InvalidResponse);
        }
        let kind = row["type"].as_u64().ok_or(Error::InvalidResponse)?;
        if matches!(kind, 0 | 2 | 5 | 15) {
            out.push(Channel::read(row, guild, id, secret)?)
        }
    }
    Ok(out)
}

impl Directory<'_> {
    /// Return the supported text, voice, announcement and forum channels.
    pub async fn channels(&self, guild_id: &str) -> Result<Vec<Channel>, Error> {
        parse::target(guild_id)?;
        let body = self
            .transport
            .read(&format!("/guilds/{guild_id}/channels"), LIST)
            .await?;
        channels(body, guild_id, self.transport.token)
    }
    /// A direct channel read requires both the reviewed channel and guild.
    pub async fn channel(&self, guild_id: &str, channel_id: &str) -> Result<Channel, Error> {
        parse::target(guild_id)?;
        parse::target(channel_id)?;
        let row = self
            .transport
            .read(&format!("/channels/{channel_id}"), OBJECT)
            .await?;
        let channel = Channel::read(&row, guild_id, channel_id, self.transport.token)?;
        if !matches!(channel.channel.kind, 0 | 2 | 5 | 15) {
            return Err(Error::WrongDestination);
        }
        Ok(channel)
    }
    pub async fn roles(&self, guild_id: &str) -> Result<Vec<Role>, Error> {
        parse::target(guild_id)?;
        let rows = self
            .transport
            .read(&format!("/guilds/{guild_id}/roles"), LIST)
            .await?;
        roles(&rows, self.transport.token)
    }
}
