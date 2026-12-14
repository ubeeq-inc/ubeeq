//! Resolve Commerce subjects from current account and profile evidence.
//! Only a durable pending intent authorizes conditional profile creation.
use super::*;
pub mod session;

pub trait Repository {
    type Tx<'a>: Transaction;
    /// A scoped write transaction. Roll back on any failure.
    fn transaction<T>(&mut self, operation: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T>;
}

/// Bind to the same deployment as the Commerce repository. Return fresh
/// identity records and never replace an existing profile.
pub trait Authority {
    fn account(&mut self, user: &str) -> Result<Option<V>>;
    fn subject(&mut self, user: &str) -> Result<Option<V>>;
    fn profile(&mut self, user: &str) -> Result<Option<V>>;
    fn create_profile_if_absent(&mut self, profile: &V) -> Result<V>;
}

pub struct Config<'a> {
    pub owner: &'a str,
    pub namespace: &'a str,
    pub prefix: &'a str,
    pub provider: &'a str,
}
impl Default for Config<'_> {
    fn default() -> Self {
        Self {
            owner: "instance-customers",
            namespace: "ubeeq-customer:",
            prefix: "cust-",
            provider: "local",
        }
    }
}

fn current(authority: &mut impl Authority, user: &str) -> Result<V> {
    let account = authority.account(user)?.ok_or(Error::AccountInactive)?;
    let subject = authority.subject(user)?.ok_or(Error::AccountInactive)?;
    if account["subjectId"] != user || account["status"] != "active" || subject["id"] != user {
        return Err(Error::AccountInactive);
    }
    if !matches!(
        subject["accountScope"].as_str(),
        Some("customer_account" | "creator_operator")
    ) {
        return Err(Error::AccountUnavailable);
    }
    Ok(subject)
}

fn intent(member: &V) -> Result<Option<&V>> {
    let Some(state) = member.get("customerAccountLifecycle") else {
        return Ok(None);
    };
    if state["schemaVersion"] != 1 || state["userId"] != member["userId"] {
        return Err(Error::AccountUnavailable);
    }
    if let Some(password) = state.get("password")
        && (password["userId"] != member["userId"]
            || string(&password["id"]).is_err()
            || !matches!(password["kind"].as_str(), Some("initial" | "change"))
            || !matches!(
                password["phase"].as_str(),
                Some("prepared" | "applied" | "unknown" | "complete" | "not_applied")
            ))
    {
        return Err(Error::AccountUnavailable);
    }
    let Some(birth) = state.get("profileBirth") else {
        return Ok(None);
    };
    if ["userId", "email", "createdAt"]
        .iter()
        .any(|k| birth[*k] != member[*k])
        || string(&birth["createdAt"]).is_err()
        || string(&birth["id"]).is_err()
        || !matches!(birth["phase"].as_str(), Some("pending" | "committed"))
        || !matches!(
            birth["origin"].as_str(),
            Some("verified_email" | "verified_standard")
        )
    {
        return Err(Error::AccountUnavailable);
    }
    Ok(Some(birth))
}

fn find(tx: &impl Transaction, config: &Config<'_>, user: &str) -> Result<Option<V>> {
    let mut records = tx.list("memberAccount")?.into_iter().filter(|r| {
        r["deploymentId"] == tx.deployment()
            && r["ownerId"] == config.owner
            && r["environment"] == "live"
            && r["userId"] == user
    });
    let Some(member) = records.next() else {
        return Ok(None);
    };
    if records.next().is_some() {
        return Err(Error::IdentityConflict);
    }
    if !matches!(member["provider"].as_str(), Some("local" | "cognito"))
        || ["commerceSubjectId", "email", "id"]
            .iter()
            .any(|k| string(&member[*k]).is_err())
    {
        return Err(Error::AccountUnavailable);
    }
    intent(&member)?;
    Ok(Some(member))
}

fn associate(
    tx: &impl Transaction,
    config: &Config<'_>,
    user: &str,
    subject: &V,
    now: &str,
) -> Result<Option<V>> {
    if let Some(existing) = find(tx, config, user)? {
        return Ok(Some(existing));
    }
    let Some(email) = subject["email"]
        .as_str()
        .filter(|s| !s.is_empty() && subject["emailVerified"] == true)
    else {
        return Ok(None);
    };
    let email = email
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
        .to_lowercase();
    validate_email(&email)?;
    let id = digest(format!("{}{}", config.namespace, email).as_bytes());
    if tx.get("memberAccount", &id)?.is_some() {
        return Err(Error::IdentityConflict);
    }
    let mut prior = None;
    for row in tx.list("customer")? {
        if row["erasedAt"].is_null() && array(&row["verifiedEmails"])?.iter().any(|s| s == &email) {
            if prior.is_some() || (!row["accountUserId"].is_null() && row["accountUserId"] != user)
            {
                return Err(Error::IdentityConflict);
            }
            prior = Some(string(&row["subjectId"])?.to_owned());
        }
    }
    let scope = json!({"deploymentId":tx.deployment(),"ownerId":config.owner,"environment":"live"});
    let account = extend(
        base(&scope, &id, now),
        json!({
            "userId":user,"email":email,"commerceSubjectId":prior.as_deref().unwrap_or(user),
            "provider":config.provider,"providerUsername":email,"passwordSetupRequired":false,
            "customerAccountLifecycle":{"schemaVersion":1,"userId":user,
                "profileBirth":{"id":Uuid::new_v4().to_string(),"origin":"verified_standard","userId":user,
                "email":email,"createdAt":now,"phase":"pending"}}
        }),
    );
    tx.insert("memberAccount", &account, None)?;
    Ok(Some(account))
}

fn ensure_profile(
    authority: &mut impl Authority,
    config: &Config<'_>,
    user: &str,
    member: &V,
) -> Result<()> {
    if let Some(birth) = intent(member)?
        && birth["phase"] == "pending"
        && authority.profile(user)?.is_none()
    {
        let username = format!("{}{}", config.prefix, &digest(user.as_bytes())[..16]);
        let saved = authority.create_profile_if_absent(&json!({
            "userId":user,"username":username,"usernameHistory":[username],"displayName":username,
            "visibility":"private","status":"active","matureContentEnabled":false,
            "createdAt":birth["createdAt"],"updatedAt":birth["createdAt"]
        }))?;
        if saved["userId"] != user {
            return Err(Error::AccountUnavailable);
        }
    }
    check_profile(authority, user).map(|_| ())
}

fn check_profile(authority: &mut impl Authority, user: &str) -> Result<V> {
    let profile = authority.profile(user)?.ok_or(Error::AccountUnavailable)?;
    if profile["userId"] != user || string(&profile["username"]).is_err() {
        return Err(Error::AccountUnavailable);
    }
    if profile["status"] == "inactive" {
        return Err(Error::AccountInactive);
    }
    Ok(profile)
}

/// Resolve an authenticated user. The repository and authority must be
/// configured by the host. No profile I/O occurs inside a Commerce write.
pub fn resolve(
    repo: &mut impl Repository,
    authority: &mut impl Authority,
    config: &Config<'_>,
    user: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<String> {
    if user.is_empty() {
        return Err(Error::AuthenticationRequired);
    }
    if config.owner.is_empty() || !matches!(config.provider, "local" | "cognito") {
        return Err(Error::AccountUnavailable);
    }
    let subject = current(authority, user)?;
    if authority
        .profile(user)?
        .is_some_and(|p| p["status"] == "inactive")
    {
        return Err(Error::AccountInactive);
    }
    let Some(member) =
        repo.transaction(|tx| associate(tx, config, user, &subject, &stamp(clock())?))?
    else {
        return Ok(user.to_owned());
    };
    ensure_profile(authority, config, user, &member)?;
    let fresh = current(authority, user)?;
    if ["accountScope", "email", "emailVerified"]
        .iter()
        .any(|k| fresh[*k] != subject[*k])
    {
        return Err(Error::IdentityConflict);
    }
    repo.transaction(|tx| {
        let mut saved = find(tx, config, user)?.ok_or(Error::AccountUnavailable)?;
        if ["id", "email", "commerceSubjectId", "provider", "createdAt"]
            .iter()
            .any(|k| saved[*k] != member[*k])
            || intent(&saved)?.map(|b| &b["id"]) != intent(&member)?.map(|b| &b["id"])
        {
            return Err(Error::IdentityConflict);
        }
        let at = clock();
        if intent(&saved)?.is_some_and(|b| b["phase"] == "pending") {
            let now = stamp(at)?;
            let birth = &mut saved["customerAccountLifecycle"]["profileBirth"];
            birth["phase"] = json!("committed");
            birth["committedAt"] = json!(now);
            saved["updatedAt"] = json!(now);
            tx.update("memberAccount", &saved)?;
        }
        let id = string(&saved["commerceSubjectId"])?;
        attach_account_customer(tx, id, user, string(&saved["email"])?, at)?;
        Ok(id.to_owned())
    })
}
