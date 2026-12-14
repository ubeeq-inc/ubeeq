//! OAuth exchange and server-side guild checks. Credentials have no Debug
//! or Serialize implementations and never form part of a public response.
use super::*;
use serde_json::json;
use ubeeq_commerce::member::session::discord::Guild;
use url::Url;
type Denial = (u16, &'static str);
type Api<T> = std::result::Result<T, Denial>;
const INVALID_RESPONSE: Denial = (503, "discord_invalid_response");
const UNAVAILABLE: Denial = (503, "discord_unavailable");
fn denial((failure, _): (Failure, u32)) -> Denial {
    match failure {
        Failure::Permissions => (503, "discord_permissions_required"),
        Failure::Invalid => INVALID_RESPONSE,
        Failure::RateLimited => (503, "discord_rate_limited"),
        Failure::BotMissing => (409, "discord_bot_not_installed"),
        Failure::ManageRoles => (409, "discord_manage_roles_required"),
        Failure::Hierarchy => (409, "discord_role_hierarchy_conflict"),
        _ => UNAVAILABLE,
    }
}
pub struct Identity {
    pub user_id: String,
    pub access_token: String,
}
pub struct Client {
    bot: Bot<()>,
    app: String,
    secret: String,
    redirect: String,
}
impl Client {
    pub fn new(app: &str, secret: &str, redirect: &str, bot: &str, token: &str) -> Api<Self> {
        let bad = (400, "invalid_discord_configuration");
        let uri = Url::parse(redirect).map_err(|_| bad)?;
        if !id(app)
            || secret.is_empty()
            || uri.scheme() != "https"
            || !uri.username().is_empty()
            || uri.password().is_some()
            || uri.fragment().is_some()
        {
            return Err(bad);
        }
        Ok(Self {
            bot: Bot::client(
                (),
                Handle::try_current().map_err(|_| UNAVAILABLE)?,
                bot,
                token,
            )
            .map_err(|_| bad)?,
            app: app.into(),
            secret: secret.into(),
            redirect: redirect.into(),
        })
    }
    pub fn urls(&self, state: &str, creator: bool) -> Value {
        let mut url = Url::parse("https://discord.com/oauth2/authorize").unwrap();
        let mut install = url.clone();
        url.query_pairs_mut()
            .append_pair("client_id", &self.app)
            .append_pair("redirect_uri", &self.redirect)
            .append_pair("response_type", "code")
            .append_pair(
                "scope",
                if creator {
                    "identify guilds"
                } else {
                    "identify"
                },
            )
            .append_pair("state", state);
        install
            .query_pairs_mut()
            .append_pair("client_id", &self.app)
            .append_pair("scope", "bot")
            .append_pair("permissions", "268435456");
        json!({"authorizationUrl":url.as_str(),"installUrl":install.as_str()})
    }
    async fn response(&self, request: reqwest::RequestBuilder) -> Api<Value> {
        Bot::<()>::send(request, false)
            .await
            .map_err(denial)?
            .ok_or(INVALID_RESPONSE)
    }
    pub async fn exchange(&self, code: &str) -> Api<Identity> {
        if code.is_empty() || code.encode_utf16().count() > 2048 {
            return Err((400, "invalid_discord_code"));
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", &self.redirect)
            .finish();
        let token = self
            .response(
                self.bot
                    .client
                    .post(format!("{}/oauth2/token", self.bot.base))
                    .basic_auth(&self.app, Some(&self.secret))
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(form),
            )
            .await?;
        if !token["token_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        {
            return Err(INVALID_RESPONSE);
        }
        let access = token["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INVALID_RESPONSE)?;
        let user = self
            .response(
                self.bot
                    .client
                    .get(format!("{}/users/@me", self.bot.base))
                    .bearer_auth(access),
            )
            .await?;
        let user_id = user["id"]
            .as_str()
            .filter(|s| id(s))
            .ok_or((400, "invalid_discord_id"))?;
        Ok(Identity {
            user_id: user_id.into(),
            access_token: access.into(),
        })
    }
    async fn managed(&self, access: &str, wanted: Option<&str>) -> Api<Vec<Value>> {
        let mut after = String::new();
        let mut result = vec![];
        for _ in 0..100 {
            let page = self
                .response(
                    self.bot
                        .client
                        .get(format!(
                            "{}/users/@me/guilds?limit=200{after}",
                            self.bot.base
                        ))
                        .bearer_auth(access),
                )
                .await?;
            let rows = page.as_array().ok_or(INVALID_RESPONSE)?;
            for row in rows {
                let key = row["id"]
                    .as_str()
                    .filter(|s| id(s))
                    .ok_or(INVALID_RESPONSE)?;
                if wanted.is_some_and(|target| key != target) {
                    continue;
                }
                let bits = row["permissions"]
                    .as_str()
                    .unwrap_or("0")
                    .parse::<u128>()
                    .map_err(|_| INVALID_RESPONSE)?;
                if row["owner"] == true || bits & (8 | 32) != 0 {
                    result.push(json!({"id":key,"name":row["name"].as_str().unwrap_or_default()}));
                }
                if wanted.is_some() {
                    return Ok(result);
                }
            }
            if rows.len() < 200 {
                return Ok(result);
            }
            after = format!(
                "&after={}",
                rows.last().unwrap()["id"]
                    .as_str()
                    .filter(|s| id(s))
                    .ok_or(INVALID_RESPONSE)?
            );
        }
        Err((409, "discord_guild_limit"))
    }
    pub async fn guilds(&self, access: &str) -> Api<Vec<Value>> {
        self.managed(access, None).await
    }
    pub async fn roles(&self, access: &str, guild: &str) -> Api<Vec<Value>> {
        if !id(guild) {
            return Err((400, "invalid_discord_id"));
        }
        if self.managed(access, Some(guild)).await?.is_empty() {
            return Err((403, "discord_server_management_required"));
        }
        let raw = self
            .bot
            .request(Method::GET, &format!("/guilds/{guild}/roles"), false)
            .await
            .map_err(denial)?
            .ok_or(INVALID_RESPONSE)?;
        let roles = raw.as_array().ok_or((409, "discord_bot_not_installed"))?;
        let held = self
            .bot
            .roles(guild, &self.bot.bot)
            .await
            .map_err(denial)?
            .ok_or((409, "discord_bot_not_installed"))?;
        let mut available = vec![];
        if roles.is_empty() {
            return Err((409, "discord_manage_roles_required"));
        }
        for role in roles {
            let key = role["id"]
                .as_str()
                .filter(|s| id(s))
                .ok_or(INVALID_RESPONSE)?;
            match manageable(roles, &held, guild, key) {
                Ok(()) => available
                    .push(json!({"id":key,"name":role["name"].as_str().ok_or(INVALID_RESPONSE)?})),
                Err((Failure::Hierarchy, _)) => continue,
                Err(e) => return Err(denial(e)),
            }
        }
        Ok(available)
    }
    pub async fn validate(&self, access: &str, guild: &Guild) -> Api<Vec<Value>> {
        let roles = self.roles(access, guild.id()).await?;
        if guild
            .roles()
            .iter()
            .any(|key| !roles.iter().any(|r| r["id"] == *key))
        {
            return Err((409, "discord_role_hierarchy_conflict"));
        }
        let invite = self
            .bot
            .request(Method::GET, &format!("/invites/{}", guild.code()), false)
            .await
            .map_err(denial)?
            .ok_or(INVALID_RESPONSE)?;
        if invite["guild"]["id"] != guild.id() {
            return Err((400, "discord_invite_server_mismatch"));
        }
        Ok(roles)
    }
}

#[cfg(test)]
mod tests;
