//! Discord permission bitsets for bot diagnostics. These observations do not
//! authorize remote writes or replace host checks for the current actor.
use super::*;

const ADMINISTRATOR: u128 = 1 << 3;
pub struct Permissions {
    guild: String,
    bot: String,
    roles: BTreeSet<String>,
    base: u128,
}
impl Permissions {
    pub(super) fn resolve(
        user: &str,
        guild: &str,
        member: &Value,
        roles: &[Role],
    ) -> Result<Self, Error> {
        if let Some(account) = member.get("user")
            && (account["id"] != user || account.get("bot").is_some_and(|b| b != true))
        {
            return Err(Error::WrongDestination);
        }
        if member.get("guild_id").is_some_and(|v| v != guild) {
            return Err(Error::WrongDestination);
        }
        let mut assigned = BTreeSet::from([guild.to_owned()]);
        for role in member["roles"].as_array().ok_or(Error::InvalidResponse)? {
            let id = role
                .as_str()
                .filter(|s| snowflake(s))
                .ok_or(Error::InvalidResponse)?;
            if !assigned.insert(id.into()) {
                return Err(Error::InvalidResponse);
            }
        }
        let mut found = 0;
        let mut base = 0;
        for role in roles {
            if assigned.contains(&role.id) {
                base |= role.permissions;
                found += 1;
            }
        }
        // A disappearing role (including @everyone) needs another read.
        if found != assigned.len() {
            return Err(Error::InvalidResponse);
        }
        Ok(Self {
            guild: guild.into(),
            bot: user.into(),
            roles: assigned,
            base,
        })
    }
    pub fn server(&self) -> u128 {
        if self.base & ADMINISTRATOR != 0 {
            u128::MAX
        } else {
            self.base
        }
    }
    /// Apply the guild's default role, aggregate the other assigned roles
    /// and finally apply the individual bot overwrite. A different guild is
    /// never eligible, even for an administrator.
    pub fn effective(&self, channel: &Channel) -> Result<u128, Error> {
        if channel.channel.guild_id != self.guild {
            return Err(Error::WrongDestination);
        }
        if self.base & ADMINISTRATOR != 0 {
            return Ok(u128::MAX);
        }
        if !channel.overwrites_observed {
            return Err(Error::InvalidResponse);
        }
        let mut layers = [(0u128, 0u128); 3];
        for overwrite in &channel.overwrites {
            let layer = if overwrite.member {
                if overwrite.id != self.bot {
                    continue;
                }
                2
            } else if overwrite.id == self.guild {
                0
            } else if self.roles.contains(&overwrite.id) {
                1
            } else {
                continue;
            };
            layers[layer].0 |= overwrite.deny;
            layers[layer].1 |= overwrite.allow;
        }
        Ok(layers
            .into_iter()
            .fold(self.base, |value, (deny, allow)| (value & !deny) | allow))
    }
}
impl Directory<'_> {
    /// Resolve only the verified bot's own membership. Retain neither the raw
    /// guild member object nor the full set of unrelated guild roles.
    pub async fn permissions(&self, guild_id: &str) -> Result<Permissions, Error> {
        parse::target(guild_id)?;
        let bot = self.identity.bot_user_id.as_str();
        let member = self
            .transport
            .read(&format!("/guilds/{guild_id}/members/{bot}"), OBJECT)
            .await?;
        let roles = self.roles(guild_id).await?;
        Permissions::resolve(bot, guild_id, &member, &roles)
    }
}
