//! Guild installs that require an authorization code grant. The host
//! consumes the opaque state before allowing a single exchange.
use super::*;
use url::Url;
pub struct Registration<'a> {
    app: &'a str,
    redirect: &'a str,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Installed {
    pub user_id: String,
    pub bot_user_id: String,
    pub guild: Guild,
}
fn valid_token(s: &str) -> bool {
    (16..=2048).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}
impl<'a> Registration<'a> {
    pub fn new(application_id: &'a str, callback: &'a str) -> Result<Self, Error> {
        parse::target(application_id)?;
        let url = Url::parse(callback).map_err(|_| Error::InvalidUrl)?;
        if url.as_str() != callback
            || callback.len() > 2048
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_some()
        {
            return Err(Error::InvalidUrl);
        }
        Ok(Self {
            app: application_id,
            redirect: callback,
        })
    }
    pub fn authorize(
        &self,
        state: &str,
        guild: Option<&str>,
        permissions: u128,
        commands: bool,
    ) -> Result<String, Error> {
        if !valid_token(state) || state.len() > 512 {
            return Err(Error::InvalidCredential);
        }
        let mut url =
            Url::parse("https://discord.com/oauth2/authorize").map_err(|_| Error::InvalidUrl)?;
        url.query_pairs_mut()
            .append_pair("client_id", self.app)
            .append_pair("redirect_uri", self.redirect)
            .append_pair("response_type", "code")
            .append_pair(
                "scope",
                if commands {
                    "identify guilds bot applications.commands"
                } else {
                    "identify guilds bot"
                },
            )
            .append_pair("integration_type", "0")
            .append_pair("permissions", &permissions.to_string())
            .append_pair("state", state);
        if let Some(id) = guild {
            parse::target(id)?;
            url.query_pairs_mut()
                .append_pair("guild_id", id)
                .append_pair("disable_guild_select", "true");
        }
        Ok(url.into())
    }
    /// The expected guild comes from the stored request. The hint is the
    /// optional query parameter. Neither one proves the grant's subject.
    pub async fn complete(
        &self,
        bot: &Directory<'_>,
        secret: &str,
        code: &str,
        expected: Option<&str>,
        hint: Option<&str>,
    ) -> Result<Installed, Error> {
        if bot.identity.application_id != self.app || !valid_token(secret) || !valid_token(code) {
            return Err(Error::InvalidCredential);
        }
        for id in [expected, hint].into_iter().flatten() {
            parse::target(id)?;
        }
        if expected.zip(hint).is_some_and(|(a, b)| a != b) {
            return Err(Error::WrongDestination);
        }
        let t = &bot.transport;
        let data = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", self.redirect)
            .finish();
        let request = t
            .client
            .post(format!("{}/oauth2/token", t.base))
            .basic_auth(self.app, Some(secret))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(data);
        let response = Inspector::read_bounded(request, LIST).await?;
        let (guild, access) = grant(&response)?;
        if [expected, hint].into_iter().flatten().any(|id| id != guild) {
            return Err(Error::WrongDestination);
        }
        let user = read(t, access, "/users/@me", OBJECT).await?;
        let user_id = parse::id(&user)?;
        if user.get("bot").is_some_and(|v| v != false)
            || user.get("system").is_some_and(|v| v != false)
            || user_id == bot.identity.bot_user_id
        {
            return Err(Error::InvalidCredential);
        }
        manager(t, access, guild).await?;
        let server = bot.guild(guild).await?;
        if [access, secret, code, t.token].iter().any(|s| {
            user_id.contains(s)
                || server.id.contains(s)
                || server.name.contains(s)
                || server.icon.as_deref().is_some_and(|i| i.contains(s))
        }) {
            return Err(Error::InvalidResponse);
        }
        Ok(Installed {
            user_id: user_id.to_owned(),
            bot_user_id: bot.identity.bot_user_id.clone(),
            guild: server,
        })
    }
}
fn grant(body: &Value) -> Result<(&str, &str), Error> {
    if !body["token_type"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("Bearer"))
    {
        return Err(Error::InvalidCredential);
    }
    let scopes = body["scope"]
        .as_str()
        .ok_or(Error::InvalidCredential)?
        .split_ascii_whitespace()
        .collect::<BTreeSet<_>>();
    if !scopes.contains("guilds") || !scopes.contains("identify") {
        return Err(Error::InvalidCredential);
    }
    let access = body["access_token"]
        .as_str()
        .filter(|s| valid_token(s))
        .ok_or(Error::InvalidCredential)?;
    let scalar = body
        .get("guild_id")
        .map(|v| {
            v.as_str()
                .filter(|s| snowflake(s))
                .ok_or(Error::InvalidResponse)
        })
        .transpose()?;
    let nested = body.get("guild").map(parse::id).transpose()?;
    if scalar.zip(nested).is_some_and(|(a, b)| a != b) {
        return Err(Error::WrongDestination);
    }
    Ok((nested.or(scalar).ok_or(Error::WrongDestination)?, access))
}
async fn read(t: &Transport<'_>, access: &str, path: &str, limit: usize) -> Result<Value, Error> {
    let request = t
        .client
        .get(format!("{}{path}", t.base))
        .bearer_auth(access);
    let body = Inspector::read_bounded(request, limit).await?;
    if parse::echoes(&body, access) || parse::echoes(&body, t.token) {
        return Err(Error::InvalidResponse);
    }
    Ok(body)
}
async fn manager(t: &Transport<'_>, access: &str, guild: &str) -> Result<(), Error> {
    let mut cursor = String::new();
    let mut seen = BTreeSet::new();
    for _ in 0..10 {
        let page = read(
            t,
            access,
            &format!("/users/@me/guilds?limit={PAGE}{cursor}"),
            LIST,
        )
        .await?;
        let rows = page
            .as_array()
            .filter(|v| v.len() <= PAGE)
            .ok_or(Error::InvalidResponse)?;
        let mut found = false;
        for row in rows {
            let id = parse::id(row)?;
            if !seen.insert(id.to_owned()) {
                return Err(Error::InvalidResponse);
            }
            if id == guild {
                let bits = row["permissions"]
                    .as_str()
                    .and_then(|s| s.parse::<u128>().ok())
                    .unwrap_or_default();
                if row["owner"] != true && bits & (8 | 32) == 0 {
                    return Err(Error::InvalidCredential);
                }
                found = true;
            }
        }
        if found {
            return Ok(());
        }
        if rows.len() < PAGE {
            break;
        }
        let last = parse::id(rows.last().ok_or(Error::InvalidResponse)?)?;
        cursor = format!("&after={last}");
    }
    Err(Error::InvalidCredential)
}
