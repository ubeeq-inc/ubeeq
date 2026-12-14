//! One-time verified email redemption. All external I/O is outside the
//! repository transaction. The host supplies current account and profile policy.
use super::*;

pub trait Registration: SessionAuthority {
    /// Called only after validating a login proof. Return a verified identity
    /// from the trusted provider. Repeated requests must resolve the same user.
    fn provision_verified_email(&mut self, address: &str) -> Result<V>;
    /// Verify current eligibility before inserting a pending profile intent.
    /// Existing elevated or inactive identities must be rejected.
    fn may_register(&mut self, user: &str) -> Result<()>;
    /// Conditionally initialize a private profile for a pending birth only.
    /// Never replace, reactivate or take ownership of an existing profile.
    fn initialize_profile(&mut self, profile: &V) -> Result<()>;
}

fn destination(value: Option<&V>) -> Result<Option<String>> {
    let Some(v) = value else { return Ok(None) };
    let path = string(v)?;
    if path.encode_utf16().count() > 2000
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('\\')
    {
        return Err(Error::InvalidRecord);
    }
    let base = url::Url::parse("https://commerce.invalid/").map_err(|_| Error::InvalidRecord)?;
    let url = base.join(path).map_err(|_| Error::InvalidRecord)?;
    if url.origin() != base.origin() || url.fragment().is_some_and(|v| !v.is_empty()) {
        return Err(Error::InvalidRecord);
    }
    let safe = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    };
    let parts = url.path().split('/').collect::<Vec<_>>();
    let allowed: &[&str] = match parts.as_slice() {
        ["", "commerce"] => &["owner", "environment"],
        ["", "commerce", "purchases"] => &["purchase", "gift"],
        ["", "commerce", "checkout", id] if safe(id) => &["cancelled"],
        ["", "buy", owner, slug]
            if safe(owner)
                && !slug.is_empty()
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') =>
        {
            &["environment"]
        }
        _ => return Err(Error::InvalidRecord),
    };
    let mut seen = std::collections::HashSet::new();
    for (name, value) in url.query_pairs() {
        if !allowed.contains(&name.as_ref())
            || !seen.insert(name.clone())
            || !match name.as_ref() {
                "owner" => safe(&value),
                "environment" => matches!(value.as_ref(), "sandbox" | "live"),
                "cancelled" => value == "1",
                "purchase" | "gift" => seen.len() == 1 && safe(&value) && value.len() <= 200,
                _ => false,
            }
        {
            return Err(Error::InvalidRecord);
        }
    }
    let mut result = url.path().to_owned();
    if let Some(query) = url.query().filter(|s| !s.is_empty()) {
        result.push('?');
        result.push_str(query);
    }
    Ok(Some(result))
}

fn proof(tx: &impl Transaction, id: &str, token: &str, at: OffsetDateTime) -> Result<V> {
    if id.is_empty() || token.is_empty() {
        return Err(Error::InvalidCredentials);
    }
    let login = tx.get("login", id)?.ok_or(Error::InvalidCredentials)?;
    if login["id"] != id
        || login["deploymentId"] != tx.deployment()
        || login["ownerId"] != "customer-auth"
        || login["environment"] != "live"
        || !login["consumedAt"].is_null()
        || login["expiresAt"]
            .as_str()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .is_none_or(|expires| expires <= at)
        || !bool::from(
            string(&login["tokenHash"])?
                .as_bytes()
                .ct_eq(digest(token.as_bytes()).as_bytes()),
        )
    {
        return Err(Error::InvalidCredentials);
    }
    let address = string(&login["email"])?;
    validate_email(address)?;
    if address.to_lowercase() != address {
        return Err(Error::InvalidEmail);
    }
    string(&login["subjectId"])?;
    Ok(login)
}

fn check_link(tx: &impl Transaction, login: &V, member: &V, config: &Config<'_>) -> Result<()> {
    let user = string(&member["userId"])?;
    if member["ownerId"] != config.owner
        || member["environment"] != "live"
        || member["deploymentId"] != tx.deployment()
        || member["provider"] != config.provider
        || member["email"] != login["email"]
    {
        return Err(Error::IdentityConflict);
    }
    let subject = string(&member["commerceSubjectId"])?;
    let old = key(json!(["customer", login["subjectId"]]));
    if login["subjectId"] != subject && tx.get("customer", &old)?.is_some() {
        for kind in ["purchase", "entitlement", "gift"] {
            if tx.list(kind)?.iter().any(|row| row["customerId"] == old) {
                return Err(Error::IdentityConflict);
            }
        }
    }
    if let Some(customer) = tx.get("customer", &key(json!(["customer", subject])))?
        && (!customer["erasedAt"].is_null()
            || !customer["accountUserId"].is_null() && customer["accountUserId"] != user)
    {
        return Err(Error::IdentityConflict);
    }
    Ok(())
}

/// Revalidate at each boundary and consume once. A failed final transaction may leave an identity
/// and a resumable member, but never a partially issued session.
pub fn redeem<R: Repository>(
    repo: &mut R,
    authority: &mut impl Registration,
    config: &Config<'_>,
    id: &str,
    token: &str,
    clock: impl Fn() -> OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
) -> Result<V>
where
    for<'a> R::Tx<'a>: Revocation,
{
    if config.owner.is_empty()
        || config.namespace.is_empty()
        || config.prefix.is_empty()
        || !matches!(config.provider, "local" | "cognito")
    {
        return Err(Error::AccountUnavailable);
    }
    let login = repo.transaction(|tx| proof(tx, id, token, clock()))?;
    let path = destination(login.get("returnPath"))?;
    let email = string(&login["email"])?;
    let member_id = digest(format!("{}{email}", config.namespace).as_bytes());
    let recheck = |tx: &R::Tx<'_>| {
        if proof(tx, id, token, clock())? != login {
            return Err(Error::InvalidCredentials);
        }
        Ok(())
    };
    let existing = repo.transaction(|tx| {
        recheck(tx)?;
        tx.get("memberAccount", &member_id)
    })?;
    let member = if let Some(member) = existing {
        member
    } else {
        let identity = authority.provision_verified_email(email)?;
        let user = string(&identity["userId"])?;
        if identity["email"] != email
            || identity["provider"] != config.provider
            || identity["accountScope"] != "customer_account"
            || identity["standardSignInRequired"] != false
            || identity["emailVerified"] != true
            || identity["account"]["status"] != "active"
            || identity["account"]["subjectId"] != user
            || !identity["passwordSetupRequired"].is_boolean()
        {
            return Err(Error::StandardSignInRequired);
        }
        authority.may_register(user)?;
        repo.transaction(|tx| {
            recheck(tx)?;
            if let Some(saved) = tx.get("memberAccount", &member_id)? {
                if saved["userId"] != user {
                    return Err(Error::IdentityConflict);
                }
                return Ok(saved);
            }
            if find(tx, config, user)?.is_some() {
                return Err(Error::IdentityConflict);
            }
            let now = stamp(clock())?;
            let scope =
                json!({"deploymentId":tx.deployment(),"ownerId":config.owner,"environment":"live"});
            let candidate = extend(
                base(&scope, &member_id, &now),
                json!({
                    "userId":user,"email":email,"commerceSubjectId":login["subjectId"],
                    "provider":config.provider,"providerUsername":identity["providerUsername"],
                    "passwordSetupRequired":identity["passwordSetupRequired"],
                    "customerAccountLifecycle":{"schemaVersion":1,"userId":user,
                        "profileBirth":{
                            "id":Uuid::new_v4().to_string(),"origin":"verified_email",
                            "userId":user,"email":email,"createdAt":now,"phase":"pending"
                        }}
                }),
            );
            check_link(tx, &login, &candidate, config)?;
            tx.insert("memberAccount", &candidate, None)?;
            Ok(candidate)
        })?
    };
    let user = string(&member["userId"])?;
    let validate_member = |tx: &R::Tx<'_>| {
        recheck(tx)?;
        check_link(tx, &login, &member, config)?;
        if member["id"] != member_id || find(tx, config, user)?.as_ref() != Some(&member) {
            return Err(Error::IdentityConflict);
        }
        Ok(())
    };
    repo.transaction(validate_member)?;
    if let Some(birth) = intent(&member)?.filter(|b| b["phase"] == "pending") {
        authority.may_register(user)?;
        let current = authority
            .current_identity(user)?
            .ok_or(Error::StandardSignInRequired)?;
        if current["userId"] != user
            || current["provider"] != config.provider
            || current["email"] != email
            || current["accountScope"] != "customer_account"
            || current["standardSignInRequired"] != false
            || current["emailVerified"] != true
            || current["account"]["status"] != "active"
            || current["account"]["subjectId"] != user
        {
            return Err(Error::StandardSignInRequired);
        }
        repo.transaction(validate_member)?;
        let username = format!("{}{}", config.prefix, &digest(user.as_bytes())[..16]);
        authority.initialize_profile(&json!({
            "userId":user,"username":username,"usernameHistory":[username],"displayName":username,
            "visibility":"private","status":"active","matureContentEnabled":false,
            "createdAt":birth["createdAt"],"updatedAt":birth["createdAt"]
        }))?;
    }
    let mut saved = refresh(repo, authority, config, member.clone(), &clock)?;
    let profile = check_profile(authority, user)?;
    verified(authority, config, &saved)?;
    let dto = credentials::account_dto(&saved, &profile)?;
    repo.transaction(|tx| {
        let at = clock();
        if proof(tx, id, token, at)? != login {
            return Err(Error::InvalidCredentials);
        }
        check_link(tx, &login, &saved, config)?;
        if find(tx, config, user)?.as_ref() != Some(&saved) {
            return Err(Error::IdentityConflict);
        }
        let now = stamp(at)?;
        if intent(&saved)?.is_some_and(|b| b["phase"] == "pending") {
            let birth = &mut saved["customerAccountLifecycle"]["profileBirth"];
            birth["phase"] = json!("committed");
            birth["committedAt"] = json!(now);
            saved["updatedAt"] = json!(now);
            tx.update("memberAccount", &saved)?;
        }
        attach_account_customer(tx, string(&saved["commerceSubjectId"])?, user, email, at)?;
        let mut consumed = login.clone();
        consumed["consumedAt"] = json!(now);
        tx.update("login", &consumed)?;
        let mut result = issue_session(
            tx,
            string(&saved["commerceSubjectId"])?,
            user,
            at,
            sign,
            "email",
        )?;
        result["account"] = dto;
        if let Some(path) = path {
            result["returnPath"] = json!(path);
        }
        Ok(result)
    })
}

mod login;
pub use login::{LoginError, begin, context};
