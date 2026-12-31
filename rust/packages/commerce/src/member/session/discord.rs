//! Discord account binding and creator configuration. The host must guard
//! creator writes with current membership checks and validate guild access
//! through the provider. Access tokens stay in the host's credential vault.
use super::*;
use customer_profile::{Ephemeral, Erasure};
use recovery::Actor;
use std::collections::BTreeMap;
use time::Duration;

pub struct Session<'a> {
    pub actor: &'a Actor<'a>,
    pub config: &'a Config<'a>,
}
pub struct Flow(V);
pub struct Setup(V);
fn unexpired(row: &V, at: OffsetDateTime) -> Result<bool> {
    Ok(OffsetDateTime::parse(string(&row["expiresAt"])?, &Rfc3339)
        .map_err(|_| Error::InvalidRecord)?
        > at)
}
fn expires(at: OffsetDateTime) -> Result<String> {
    stamp(
        at.checked_add(Duration::minutes(10))
            .ok_or(Error::InvalidRecord)?,
    )
}
fn standard(actor: &Actor<'_>) -> Result<String> {
    match actor {
        Actor::Standard { user, .. } if !user.is_empty() => Ok(user.to_string()),
        _ => Err(Error::AuthenticationRequired),
    }
}
impl Session<'_> {
    pub fn begin(
        &self,
        tx: &impl Transaction,
        owner: Option<&str>,
        environment: &str,
        at: OffsetDateTime,
        sign: impl FnOnce(&[u8]) -> String,
    ) -> Result<String> {
        if !matches!(environment, "live" | "sandbox") || owner == Some("") {
            return Err(Error::InvalidRecord);
        }
        let customer = self.actor.customer(tx, self.config, at, None)?;
        let subject = string(&customer["subjectId"])?;
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":owner.unwrap_or(subject),"environment":environment});
        let id = Uuid::new_v4().to_string();
        let token = sign(json!([tx.deployment(), "oauth", id]).to_string().as_bytes());
        if token.is_empty() || token.contains('.') {
            return Err(Error::InvalidCredentials);
        }
        let mut row = extend(
            base(&scope, &id, &stamp(at)?),
            json!({"customerId":customer["id"],"tokenHash":digest(token.as_bytes()),"expiresAt":expires(at)?}),
        );
        if owner.is_some() {
            row["creatorSubjectId"] = json!(standard(self.actor)?);
        }
        tx.insert("oauth", &row, None)?;
        Ok(format!("{id}.{token}"))
    }
    pub fn inspect(&self, tx: &impl Transaction, state: &str, at: OffsetDateTime) -> Result<Flow> {
        let (id, token) = state
            .split_once('.')
            .filter(|(id, t)| !id.is_empty() && !t.is_empty() && !t.contains('.'))
            .ok_or(Error::InvalidCredentials)?;
        let row = tx.get("oauth", id)?.ok_or(Error::InvalidCredentials)?;
        let customer = self.actor.customer(tx, self.config, at, None)?;
        if row["deploymentId"] != tx.deployment()
            || row["id"] != id
            || row["customerId"] != customer["id"]
            || !row["consumedAt"].is_null()
            || !unexpired(&row, at)?
            || !bool::from(
                string(&row["tokenHash"])?
                    .as_bytes()
                    .ct_eq(digest(token.as_bytes()).as_bytes()),
            )
        {
            return Err(Error::InvalidCredentials);
        }
        if !row["creatorSubjectId"].is_null() && row["creatorSubjectId"] != standard(self.actor)? {
            return Err(Error::InvalidCredentials);
        }
        string(&row["ownerId"])?;
        Ok(Flow(row))
    }
    /// Commit before exchanging the code. Require the exact inspected state.
    pub fn consume(
        &self,
        tx: &impl Transaction,
        state: &str,
        inspected: &Flow,
        at: OffsetDateTime,
    ) -> Result<Flow> {
        let mut flow = self.inspect(tx, state, at)?;
        if flow.0 != inspected.0 {
            return Err(Error::StaleRevision);
        }
        flow.0["consumedAt"] = json!(stamp(at)?);
        tx.update("oauth", &flow.0)?;
        Ok(flow)
    }
    fn verify(&self, tx: &impl Transaction, flow: &Flow, at: OffsetDateTime) -> Result<V> {
        let row = &flow.0;
        let customer = self.actor.customer(tx, self.config, at, None)?;
        if row["consumedAt"].is_null()
            || row["deploymentId"] != tx.deployment()
            || customer["id"] != row["customerId"]
            || tx.get("oauth", string(&row["id"])?)?.as_ref() != Some(row)
            || !unexpired(row, at)?
        {
            return Err(Error::InvalidCredentials);
        }
        if flow.creator().is_some() && row["creatorSubjectId"] != standard(self.actor)? {
            return Err(Error::ForeignScope);
        }
        Ok(customer)
    }
    pub fn link(
        &self,
        tx: &impl Transaction,
        flow: Flow,
        user: &str,
        at: OffsetDateTime,
    ) -> Result<()> {
        if flow.creator().is_some() || !numeric(user) {
            return Err(Error::InvalidRecord);
        }
        let mut customer = self.verify(tx, &flow, at)?;
        customer["discordUserId"] = json!(user);
        tx.update("customer", &customer)?;
        let id = string(&customer["id"])?;
        let mut scopes = BTreeMap::new();
        for row in tx
            .list("entitlement")?
            .into_iter()
            .chain(tx.list("discordRole")?)
        {
            if row["customerId"] == id {
                scopes.insert(key(json!([row["ownerId"], row["environment"]])), row);
            }
        }
        for scope in scopes.values() {
            delivery::queue_roles(tx, scope, id, &stamp(at)?)?;
        }
        Ok(())
    }
    pub fn start_setup(
        &self,
        tx: &impl Transaction,
        flow: Flow,
        reference: &str,
        at: OffsetDateTime,
    ) -> Result<String> {
        self.verify(tx, &flow, at)?;
        if flow.creator().is_none() || reference.is_empty() {
            return Err(Error::ForeignScope);
        }
        let id = Uuid::new_v4().to_string();
        let row = extend(
            base(&flow.0, &id, &stamp(at)?),
            json!({"customerId":flow.0["customerId"],"subjectId":standard(self.actor)?,"credentialReference":reference,"expiresAt":expires(at)?}),
        );
        tx.insert("discordSetup", &row, None)?;
        Ok(id)
    }
    pub fn setup(
        &self,
        tx: &impl Transaction,
        owner: &str,
        id: &str,
        at: OffsetDateTime,
    ) -> Result<Setup> {
        let row = tx
            .get("discordSetup", id)?
            .ok_or(Error::InvalidCredentials)?;
        if row["deploymentId"] != tx.deployment()
            || row["id"] != id
            || row["ownerId"] != owner
            || row["subjectId"] != standard(self.actor)?
            || row["customerId"] != self.actor.customer(tx, self.config, at, None)?["id"]
            || !row["consumedAt"].is_null()
            || !unexpired(&row, at)?
        {
            return Err(Error::InvalidCredentials);
        }
        string(&row["credentialReference"])?;
        Ok(Setup(row))
    }
    pub fn configure(
        &self,
        tx: &impl Transaction,
        source: Source<'_>,
        guild: &Guild,
        labels: &[V],
        at: OffsetDateTime,
    ) -> Result<bool> {
        let row = match source {
            Source::Direct(flow) => {
                self.verify(tx, flow, at)?;
                if flow.creator().is_none() {
                    return Err(Error::ForeignScope);
                }
                &flow.0
            }
            Source::Setup(setup) => {
                if self
                    .setup(
                        tx,
                        string(&setup.0["ownerId"])?,
                        string(&setup.0["id"])?,
                        at,
                    )?
                    .0
                    != setup.0
                {
                    return Err(Error::StaleRevision);
                }
                &setup.0
            }
        };
        if tx
            .list("guild")?
            .iter()
            .any(|r| r["guildId"] == guild.id && r["environment"] != row["environment"])
        {
            return Ok(false);
        }
        let id = key(json!([
            "guild",
            row["ownerId"],
            row["environment"],
            guild.id
        ]));
        let now = stamp(at)?;
        let mut record = extend(
            base(row, &id, &now),
            json!({"guildId":guild.id,"roleIds":guild.roles,"inviteUrl":guild.invite}),
        );
        if matches!(source, Source::Setup(_)) {
            let mut names = json!({});
            for role in &guild.roles {
                let value = labels
                    .iter()
                    .find(|r| r["id"] == *role)
                    .ok_or(Error::InvalidRecord)?;
                names[role] = json!(string(&value["name"])?);
            }
            record["roleLabels"] = names;
            let mut done = row.clone();
            done["consumedAt"] = json!(now);
            tx.update("discordSetup", &done)?;
        }
        if tx.get("guild", &id)?.is_some() {
            tx.update("guild", &record)?
        } else {
            tx.insert("guild", &record, None)?
        }
        tx.insert("audit",&extend(base(row,&Uuid::new_v4().to_string(),&now),json!({"actorId":standard(self.actor)?,"resourceId":guild.id,"action":"discord.configure"})),None)?;
        Ok(true)
    }
}
impl Flow {
    pub fn creator(&self) -> Option<&str> {
        self.0["creatorSubjectId"]
            .as_str()
            .and_then(|_| self.0["ownerId"].as_str())
    }
}
pub enum Source<'a> {
    Direct(&'a Flow),
    Setup(&'a Setup),
}
impl Setup {
    pub fn reference(&self) -> &str {
        self.0["credentialReference"].as_str().unwrap()
    }
    pub fn cleanup(tx: &impl Transaction, at: OffsetDateTime) -> Result<Vec<Self>> {
        let mut pending = vec![];
        for row in tx.list("discordSetup")? {
            if row["deploymentId"] != tx.deployment() {
                return Err(Error::ForeignScope);
            }
            if !row["consumedAt"].is_null() || !unexpired(&row, at)? {
                string(&row["credentialReference"])?;
                pending.push(Self(row));
            }
        }
        Ok(pending)
    }
    /// Match the exact pending setup returned by `Session::setup` to the
    /// single transition made by `Session::configure`. A missing row means
    /// another pass finished cleanup. It never authorizes a vault lookup.
    pub fn confirmed_consumption(
        &self,
        tx: &impl Transaction,
        at: OffsetDateTime,
    ) -> Result<Option<Self>> {
        if self.0["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if !self.0["consumedAt"].is_null() {
            return Err(Error::StaleRevision);
        }
        let Some(row) = tx.get("discordSetup", string(&self.0["id"])?)? else {
            return Ok(None);
        };
        let mut expected = self.0.clone();
        expected["consumedAt"] = row["consumedAt"].clone();
        if row["consumedAt"].is_null() || row != expected {
            return Err(Error::StaleRevision);
        }
        let timestamp = |field: &str| {
            OffsetDateTime::parse(string(&row[field])?, &Rfc3339).map_err(|_| Error::InvalidRecord)
        };
        let consumed = timestamp("consumedAt")?;
        if consumed > at || consumed < timestamp("createdAt")? || !unexpired(&row, consumed)? {
            return Err(Error::StaleRevision);
        }
        Ok(Some(Self(row)))
    }

    /// Re-read the entire selected row before a cleanup side effect or commit.
    /// A recycled ID, including one with the same credential reference,
    /// cannot authorize removal of its replacement. Returns the setup and
    /// owner IDs only while the original record remains due.
    pub fn cleanup_identity(
        &self,
        tx: &impl Transaction,
        at: OffsetDateTime,
    ) -> Result<(&str, &str)> {
        let id = string(&self.0["id"])?;
        let owner = string(&self.0["ownerId"])?;
        if self.0["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if tx.get("discordSetup", id)?.as_ref() != Some(&self.0) {
            return Err(Error::StaleRevision);
        }
        let live = unexpired(&self.0, at)?;
        if let Some(raw) = self.0.get("consumedAt").filter(|v| !v.is_null()) {
            let consumed =
                OffsetDateTime::parse(string(raw)?, &Rfc3339).map_err(|_| Error::InvalidRecord)?;
            if consumed > at {
                return Err(Error::StaleRevision);
            }
        } else if live {
            return Err(Error::StaleRevision);
        }
        string(&self.0["credentialReference"])?;
        Ok((id, owner))
    }

    /// Only after the host has removed the vault credential.
    pub fn removed(&self, tx: &impl Erasure, at: OffsetDateTime) -> Result<()> {
        let id = string(&self.0["id"])?;
        if let Some(row) = tx.get("discordSetup", id)? {
            if row == self.0 {
                self.cleanup_identity(tx, at)?;
            } else if self.confirmed_consumption(tx, at)?.is_none() {
                return Err(Error::StaleRevision);
            }
            tx.remove_ephemeral(Ephemeral::DiscordSetup, id)?;
        }
        Ok(())
    }
}
fn numeric(id: &str) -> bool {
    !id.is_empty() && id.len() <= 22 && id.bytes().all(|c| c.is_ascii_digit())
}
pub struct Guild {
    id: String,
    roles: Vec<String>,
    invite: String,
    code: String,
}
impl Guild {
    pub fn parse(input: &V) -> std::result::Result<Self, &'static str> {
        let id = input["guildId"]
            .as_str()
            .filter(|s| numeric(s))
            .ok_or("invalid_discord_guild")?;
        let roles = input["roleIds"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("discord_roles_required")?
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| numeric(s))
                    .map(str::to_owned)
                    .ok_or("invalid_discord_guild")
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let bad = "invalid_discord_invite";
        let invite = input["inviteUrl"].as_str().ok_or(bad)?;
        let url = url::Url::parse(invite).map_err(|_| bad)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port().is_some()
        {
            return Err(bad);
        }
        let code = match url.host_str() {
            Some("discord.gg") => url.path().strip_prefix('/'),
            Some("discord.com") => url.path().strip_prefix("/invite/"),
            _ => None,
        }
        .ok_or(bad)?;
        let code = code.strip_suffix('/').unwrap_or(code);
        if code.is_empty()
            || !code
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(bad);
        }
        Ok(Self {
            id: id.into(),
            roles,
            invite: invite.into(),
            code: code.into(),
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn roles(&self) -> &[String] {
        &self.roles
    }
    pub fn code(&self) -> &str {
        &self.code
    }
}
