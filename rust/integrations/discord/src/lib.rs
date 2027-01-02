//! Discord bot transport, OAuth, server inventory, channel edits and webhook inspection.
#![forbid(unsafe_code)]
pub mod connection_test;
pub mod oauth;
pub mod server;
pub mod webhook;
use reqwest::{Client, Method, StatusCode, header::HeaderValue};
use serde_json::Value;
use std::time::Duration;
use tokio::runtime::Handle;
use ubeeq_commerce::{
    Error, Result,
    discord::{Lease, Locked, Locks, Provider, Target},
};

use ubeeq_commerce::discord::{Failure, Reply};
const INVALID: (Failure, u32) = (Failure::Invalid, 0);
pub struct Bot<L> {
    locks: L,
    client: Client,
    bot: String,
    auth: HeaderValue,
    runtime: Handle,
    base: String,
}
pub struct Guard<'a, L: Locks> {
    bot: &'a Bot<L>,
    lease: L::Guard,
}
fn id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 22 && s.bytes().all(|c| c.is_ascii_digit())
}
fn retry(header: &str) -> u32 {
    let text = header.trim();
    if let Ok(seconds) = text.parse::<f64>()
        && seconds.is_finite()
        && seconds >= 0.
    {
        return seconds.ceil().min(86400.) as u32;
    }
    use time::{OffsetDateTime, format_description::well_known::Rfc2822};
    OffsetDateTime::parse(&text.replace(" GMT", " +0000"), &Rfc2822)
        .map(|date| {
            (date.unix_timestamp() - OffsetDateTime::now_utc().unix_timestamp()).clamp(0, 86400)
                as u32
        })
        .unwrap_or(0)
}
impl<L: Locks> Bot<L> {
    pub fn new(locks: L, runtime: Handle, bot: &str, token: &str) -> Result<Self> {
        if runtime.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
            return Err(Error::InvalidRecord);
        }
        Self::client(locks, runtime, bot, token)
    }
}
impl<L> Bot<L> {
    fn client(locks: L, runtime: Handle, bot: &str, token: &str) -> Result<Self> {
        if !id(bot) || token.trim().is_empty() {
            return Err(Error::InvalidRecord);
        }
        let mut auth =
            HeaderValue::from_str(&format!("Bot {token}")).map_err(|_| Error::InvalidRecord)?;
        auth.set_sensitive(true);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Storage)?;
        Ok(Self {
            locks,
            runtime,
            client,
            bot: bot.into(),
            auth,
            base: "https://discord.com/api/v10".into(),
        })
    }
    async fn request(
        &self,
        method: Method,
        path: &str,
        allow_missing: bool,
    ) -> Reply<Option<Value>> {
        let request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .header("authorization", self.auth.clone())
            .header("content-type", "application/json");
        Self::send(request, allow_missing).await
    }
    async fn send(request: reqwest::RequestBuilder, allow_missing: bool) -> Reply<Option<Value>> {
        let mut response = request
            .send()
            .await
            .map_err(|_| (Failure::Unavailable, 0))?;
        if allow_missing && response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            let reason = match response.status() {
                StatusCode::TOO_MANY_REQUESTS => Failure::RateLimited,
                StatusCode::FORBIDDEN => Failure::Permissions,
                _ => Failure::Unavailable,
            };
            return Err((
                reason,
                response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .map(retry)
                    .unwrap_or_default(),
            ));
        }
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(Some(Value::Null));
        }
        let mut body = vec![];
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| (Failure::Unavailable, 0))?
        {
            if chunk.len() > 2 * 1024 * 1024 - body.len() {
                return Err(INVALID);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map(Some).map_err(|_| INVALID)
    }
    async fn roles(&self, guild: &str, user: &str) -> Reply<Option<Vec<String>>> {
        let Some(row) = self
            .request(
                Method::GET,
                &format!("/guilds/{guild}/members/{user}"),
                true,
            )
            .await?
        else {
            return Ok(None);
        };
        row["roles"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| id(s))
                    .map(str::to_owned)
                    .ok_or(INVALID)
            })
            .collect::<Reply<_>>()
            .map(Some)
    }
    async fn validate(&self, guild: &str, role: &str) -> Reply<()> {
        let list = self
            .request(Method::GET, &format!("/guilds/{guild}/roles"), false)
            .await?
            .ok_or(INVALID)?;
        let held = self
            .roles(guild, &self.bot)
            .await?
            .ok_or((Failure::BotMissing, 0))?;
        manageable(list.as_array().ok_or(INVALID)?, &held, guild, role)
    }
}
fn manageable(list: &[Value], held: &[String], guild: &str, role: &str) -> Reply<()> {
    use std::cmp::Reverse;
    let mut highest = None;
    let mut target = None;
    let mut permissions = 0u128;
    for row in list {
        let Some(key) = row["id"].as_str().filter(|s| id(s)) else {
            return Err(INVALID);
        };
        let Some(pos) = row["position"].as_u64() else {
            return Err(INVALID);
        };
        let rank = (pos, Reverse(key.parse::<u128>().unwrap()));
        if key == guild || held.iter().any(|r| r == key) {
            let Ok(bits) = row["permissions"].as_str().unwrap_or("0").parse::<u128>() else {
                return Err(INVALID);
            };
            permissions |= bits;
            highest = highest.max(Some(rank));
        }
        if key == role && role != guild && row["managed"] == false {
            target = Some(rank);
        }
    }
    if permissions & (268435456 | 8) == 0 {
        return Err((Failure::ManageRoles, 0));
    }
    if target.is_none() || target >= highest {
        return Err((Failure::Hierarchy, 0));
    }
    Ok(())
}
impl<L: Locks> Provider for Bot<L> {
    type Guard<'a>
        = Guard<'a, L>
    where
        Self: 'a;
    fn lock(&mut self, owner: &str) -> Result<Self::Guard<'_>> {
        Ok(Guard {
            bot: self,
            lease: self.locks.acquire_role(owner)?,
        })
    }
}
impl<L: Locks> Locked for Guard<'_, L> {
    fn member(&mut self, target: &Target) -> Reply<Option<bool>> {
        let (g, u, r) = target.guild_user_role();
        self.bot
            .runtime
            .block_on(self.bot.roles(g, u))
            .map(|roles| roles.map(|ids| ids.iter().any(|s| s == r)))
    }
    fn validate_and_set(&mut self, target: &Target, present: bool) -> Reply<()> {
        let (g, u, r) = target.guild_user_role();
        self.write(g, u, r, present)
    }
}
impl<L: Locks> Guard<'_, L> {
    fn write(&self, g: &str, u: &str, r: &str, present: bool) -> Reply<()> {
        self.bot.runtime.block_on(self.bot.validate(g, r))?;
        self.lease.verify().map_err(|_| (Failure::Unavailable, 0))?;
        self.bot
            .runtime
            .block_on(self.bot.request(
                if present { Method::PUT } else { Method::DELETE },
                &format!("/guilds/{g}/members/{u}/roles/{r}"),
                false,
            ))
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests;
