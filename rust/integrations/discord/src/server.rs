//! Verified bot credentials and guild operations. The host decides which
//! server and Creator an actor may manage. No public method accepts a URL,
//! HTTP headers, arbitrary request body or provider route.
pub use super::webhook::Error;
use super::webhook::{self, Inspector, label, snowflake};
use reqwest::{Client, header::HeaderValue};
use serde_json::Value;
use std::collections::BTreeSet;

pub mod authorization;
pub mod edit;
mod guild;
mod parse;
mod permissions;
pub use guild::{Channel, Overwrite, Role};
pub use permissions::Permissions;
#[cfg(test)]
mod tests;

const API: &str = "https://discord.com/api/v10";
const OBJECT: usize = 256 * 1024;
const LIST: usize = 4 * 1024 * 1024;
const PAGE: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub struct BotIdentity {
    pub application_id: String,
    pub bot_user_id: String,
    pub username: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Guild {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
}

/// The token and transport never implement Debug or serialization.
/// Construct a new directory when credentials rotate.
pub struct Directory<'a> {
    transport: Transport<'a>,
    identity: BotIdentity,
}

struct Transport<'a> {
    token: &'a str,
    auth: HeaderValue,
    base: String,
    client: Client,
}
impl<'a> Transport<'a> {
    fn new(token: &'a str) -> Result<Self, Error> {
        let token = token.trim();
        if !(20..=500).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::InvalidCredential);
        }
        let mut auth =
            HeaderValue::from_str(&format!("Bot {token}")).map_err(|_| Error::InvalidCredential)?;
        auth.set_sensitive(true);
        let client = Inspector::client()?;
        Ok(Self {
            token,
            auth,
            base: API.into(),
            client,
        })
    }
    async fn read(&self, path: &str, limit: usize) -> Result<Value, Error> {
        let request = self
            .client
            .get(format!("{}{path}", self.base))
            .header("authorization", self.auth.clone());
        let body = Inspector::read_bounded(request, limit).await?;
        // Reject an echoed credential even in an ID, a numeric string or
        // an escaped JSON value before projecting any server fields.
        if parse::echoes(&body, self.token) {
            return Err(Error::InvalidResponse);
        }
        Ok(body)
    }
}

impl<'a> Directory<'a> {
    /// Verify both the bot user and its application before any guild operation.
    pub async fn verify(token: &'a str) -> Result<Self, Error> {
        Self::authenticate(Transport::new(token)?).await
    }
    async fn authenticate(transport: Transport<'a>) -> Result<Self, Error> {
        let me = transport.read("/users/@me", OBJECT).await?;
        if me["bot"] != true {
            return Err(Error::InvalidCredential);
        }
        let app = transport.read("/applications/@me", OBJECT).await?;
        let identity = parse::identity(&me, &app, transport.token)?;
        Ok(Self {
            transport,
            identity,
        })
    }
    pub fn identity(&self) -> &BotIdentity {
        &self.identity
    }

    /// Bind both identities on reconnect and every later inventory read.
    pub fn matches(&self, app: &str, user: &str) -> bool {
        self.identity.application_id == app && self.identity.bot_user_id == user
    }

    /// Fetch at most 200 guilds. A full page can be continued after the last
    /// ID. Cross-page duplicate detection and any persisted cursor are scoped
    /// to the same bot and credential revision by the host.
    pub async fn guild_page(&self, after: Option<&str>) -> Result<Vec<Guild>, Error> {
        let mut path = format!("/users/@me/guilds?limit={PAGE}");
        if let Some(id) = after {
            parse::target(id)?;
            path.push_str("&after=");
            path.push_str(id);
        }
        let rows = self.transport.read(&path, LIST).await?;
        parse::page(&rows, after, self.transport.token)
    }

    pub async fn guild(&self, id: &str) -> Result<Guild, Error> {
        parse::target(id)?;
        let row = self.transport.read(&format!("/guilds/{id}"), LIST).await?;
        let guild = parse::guild(&row, self.transport.token)?;
        if guild.id != id {
            return Err(Error::WrongDestination);
        }
        Ok(guild)
    }
}

/// The host chooses the requested permissions. Disabling selection binds
/// an invitation to the reviewed guild. Recheck the returned identity.
pub fn invite(
    application_id: &str,
    guild_id: Option<&str>,
    permissions: u128,
) -> Result<String, Error> {
    parse::target(application_id)?;
    let mut url =
        url::Url::parse("https://discord.com/oauth2/authorize").map_err(|_| Error::InvalidUrl)?;
    url.query_pairs_mut()
        .append_pair("client_id", application_id)
        .append_pair("scope", "bot applications.commands")
        .append_pair("integration_type", "0")
        .append_pair("permissions", &permissions.to_string());
    if let Some(guild) = guild_id {
        parse::target(guild)?;
        url.query_pairs_mut()
            .append_pair("guild_id", guild)
            .append_pair("disable_guild_select", "true");
    }
    Ok(url.into())
}
