//! Authenticate existing Commerce sessions without provisioning users.
use super::*;
pub mod binding;
pub mod credentials;
pub mod customer_profile;
#[cfg(feature = "access")]
pub mod discord;
pub mod email;
#[cfg(feature = "access")]
pub mod library;
#[cfg(feature = "access")]
pub mod download;
mod password;
pub mod recovery;
/// Unsupported is only for providers without a receipt lookup.
pub enum Receipt {
    Unsupported,
    Missing,
    Found(V),
}
use subtle::ConstantTimeEq;
use time::format_description::well_known::Rfc3339;

/// Implement with the same tenant's current customer identity provider.
/// Verify provider configuration on each current_identity call.
pub trait SessionAuthority: Authority {
    fn password_receipt(&mut self, _user: &str, _operation: &str) -> Result<Receipt> {
        Ok(Receipt::Unsupported)
    }
    /// Run the callback under the current provider and profile authority.
    fn with_password_authority<T>(
        &mut self,
        _user: &str,
        _accept: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        Err(Error::PasswordRecoveryRequired)
    }

    fn ordinary_customer(&mut self, user: &str) -> Result<bool>;
    fn current_identity(&mut self, user: &str) -> Result<Option<V>>;
}

pub trait Revocation: Transaction {
    fn remove_session(&self, id: &str) -> Result<()>;
}

fn authenticated(tx: &impl Transaction, credential: &str) -> Result<Option<V>> {
    let Some((id, secret)) = credential.split_once('.') else {
        return Ok(None);
    };
    if id.is_empty()
        || secret.is_empty()
        || secret.contains('.')
        || credential.encode_utf16().count() > 1000
        || credential
            .chars()
            .any(|c| c.is_whitespace() || c == '\u{feff}')
    {
        return Ok(None);
    }
    let Some(row) = tx.get("session", id)? else {
        return Ok(None);
    };
    if row["deploymentId"] != tx.deployment()
        || row["environment"] != "live"
        || row["id"] != id
        || row["ownerId"] != row["customerId"]
        || string(&row["customerId"]).is_err()
    {
        return Err(Error::ForeignScope);
    }
    let expected = string(&row["tokenHash"])?;
    Ok(bool::from(
        expected
            .as_bytes()
            .ct_eq(digest(secret.as_bytes()).as_bytes()),
    )
    .then_some(row))
}

/// Sign-out remains idempotent even after expiration or customer erasure.
pub fn revoke(tx: &impl Revocation, credential: &str) -> Result<()> {
    if let Some(row) = authenticated(tx, credential)? {
        tx.remove_session(string(&row["id"])?)?;
    }
    Ok(())
}

fn live(tx: &impl Transaction, credential: &str, now: OffsetDateTime) -> Result<Option<(V, V)>> {
    let Some(row) = authenticated(tx, credential)? else {
        return Ok(None);
    };
    let parse = |v: &V| OffsetDateTime::parse(v.as_str()?, &Rfc3339).ok();
    if parse(&row["expiresAt"]).is_none_or(|expiry| expiry <= now)
        || parse(&row["createdAt"]).is_none()
    {
        return Ok(None);
    }
    let id = string(&row["customerId"])?;
    let Some(customer) = tx.get("customer", id)? else {
        return Ok(None);
    };
    if !customer["erasedAt"].is_null() {
        return Ok(None);
    }
    if !same(&row, &customer)
        || customer["id"] != id
        || key(json!(["customer", string(&customer["subjectId"])?])) != id
    {
        return Err(Error::ForeignScope);
    }
    Ok(Some((row, customer)))
}

/// Commerce subject for customer-only flows. Does not confer account authority.
pub fn customer_subject(
    tx: &impl Transaction,
    credential: &str,
    now: OffsetDateTime,
) -> Result<Option<String>> {
    live(tx, credential, now)?
        .map(|(_, customer)| string(&customer["subjectId"]).map(str::to_owned))
        .transpose()
}

fn snapshot(
    tx: &impl Transaction,
    config: &Config<'_>,
    credential: &str,
    now: OffsetDateTime,
) -> Result<Option<(V, V, V)>> {
    let Some((row, customer)) = live(tx, credential, now)? else {
        return Ok(None);
    };
    let Ok(user) = string(&row["accountUserId"]) else {
        return Ok(None);
    };
    if customer["accountUserId"] != user {
        return Ok(None);
    }
    let Some(member) = find(tx, config, user)? else {
        return Ok(None);
    };
    if member["commerceSubjectId"] != customer["subjectId"] {
        return Ok(None);
    }
    Ok(Some((row, customer, member)))
}

fn identity_state(
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    member: &V,
) -> Result<(V, bool)> {
    let user = string(&member["userId"])?;
    if member["provider"] == "local" && !member["passwordHash"].is_null() {
        return Err(Error::IdentityMigrationRequired);
    }
    let subject = current(authority, user)?;
    let identity = authority
        .current_identity(user)?
        .ok_or(Error::StandardSignInRequired)?;
    if subject["accountScope"] != "customer_account"
        || subject["emailVerified"] != true
        || !authority.ordinary_customer(user)?
        || identity["userId"] != user
        || identity["account"]["subjectId"] != user
        || identity["account"]["status"] != "active"
        || identity["accountScope"] != "customer_account"
        || identity["emailVerified"] != true
        || identity["standardSignInRequired"] != false
        || identity["provider"] != member["provider"]
        || member["provider"] != config.provider
        || [&subject, &identity].iter().any(|v| {
            v["email"]
                .as_str()
                .is_none_or(|s| s.to_lowercase() != member["email"])
        })
    {
        return Err(Error::StandardSignInRequired);
    }
    let setup = identity["passwordSetupRequired"]
        .as_bool()
        .ok_or(Error::PasswordRecoveryRequired)?;
    Ok((subject, setup))
}

fn verified(authority: &mut impl SessionAuthority, config: &Config<'_>, member: &V) -> Result<V> {
    let (subject, setup) = identity_state(authority, config, member)?;
    let password = &member["customerAccountLifecycle"]["password"];
    if !password.is_null() && !password::settled(password)
        || !member["passwordSetupRequired"].is_boolean()
        || member["passwordSetupRequired"] != setup
    {
        return Err(Error::PasswordRecoveryRequired);
    }
    Ok(subject)
}

/// Re-read the session and association after external authority checks.
/// No Commerce write transaction crosses the identity provider boundary.
pub fn resolve_auth<R: Repository>(
    repo: &mut R,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Option<V>>
where
    for<'a> R::Tx<'a>: Revocation,
{
    let Some((member, subject, _)) =
        authenticated_member(repo, authority, config, credential, clock)?
    else {
        return Ok(None);
    };
    Ok(Some(extend(
        subject,
        json!({"id":member["userId"],"roles":[],"scopes":["commerce.customer"],"accountScope":"customer_account","email":member["email"],"emailVerified":true}),
    )))
}

/// Current SDK proof, obtained from the authority rather than request claims.
pub struct Proof {
    pub user: String,
    pub expires_at: OffsetDateTime,
}

/// The host must revalidate the exact SDK credential and hold its local
/// session and password authority across the accepting Commerce operation.
/// Association preparation can commit independently before this guard.
pub trait LocalAuthority: SessionAuthority {
    fn verify_session(&mut self, credential: &str) -> Result<Proof>;
    fn with_verified_session<T>(
        &mut self,
        credential: &str,
        accept: impl FnOnce(&mut Self, Proof) -> Result<T>,
    ) -> Result<T>;
}

/// Exchange an SDK credential for a Commerce credential. The signer must
/// produce an unpadded base64url HMAC-SHA256 of the supplied bytes.
pub fn issue_local(
    repo: &mut impl Repository,
    authority: &mut impl LocalAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
) -> Result<V> {
    if config.provider != "local"
        || credential.is_empty()
        || credential.encode_utf16().count() > 1000
    {
        return Err(Error::AuthenticationRequired);
    }
    let proof = authority.verify_session(credential)?;
    let user = proof.user.as_str();
    if user.is_empty() || proof.expires_at <= clock() {
        return Err(Error::AuthenticationRequired);
    }
    let live = current(authority, user)?;
    if live["accountScope"] != "customer_account"
        || live["emailVerified"] != true
        || !authority.ordinary_customer(user)?
    {
        return Err(Error::StandardSignInRequired);
    }
    let subject = resolve(repo, authority, config, user, &clock)?;
    authority.with_verified_session(credential, |authority, confirmed| {
        if confirmed.user != user || confirmed.expires_at <= clock() {
            return Err(Error::AuthenticationRequired);
        }
        let member = repo
            .transaction(|tx| find(tx, config, user))?
            .ok_or(Error::AccountUnavailable)?;
        if member["commerceSubjectId"] != subject {
            return Err(Error::IdentityConflict);
        }
        verified(authority, config, &member)?;
        check_profile(authority, user)?;
        repo.transaction(|tx| {
            let at = clock();
            if confirmed.expires_at <= at {
                return Err(Error::AuthenticationRequired);
            }
            if find(tx, config, user)?.as_ref() != Some(&member) {
                return Err(Error::IdentityConflict);
            }
            create_session(tx, &subject, user, at, sign)
        })
    })
}

fn create_session(
    tx: &impl Transaction,
    subject: &str,
    user: &str,
    at: OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
) -> Result<V> {
    issue_session(tx, subject, user, at, sign, "password")
}

fn issue_session(
    tx: &impl Transaction,
    subject: &str,
    user: &str,
    at: OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
    assurance: &str,
) -> Result<V> {
    let customer_id = key(json!(["customer", subject]));
    let customer = tx
        .get("customer", &customer_id)?
        .ok_or(Error::IdentityConflict)?;
    if customer["accountUserId"] != user
        || !customer["erasedAt"].is_null()
        || customer["subjectId"] != subject
        || customer["id"] != customer_id
        || customer["ownerId"] != customer_id
        || customer["environment"] != "live"
        || customer["deploymentId"] != tx.deployment()
    {
        return Err(Error::IdentityConflict);
    }
    let id = Uuid::new_v4().to_string();
    let secret = sign(
        json!([tx.deployment(), "session", id])
            .to_string()
            .as_bytes(),
    );
    if secret.len() != 43
        || !secret
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(Error::AccountUnavailable);
    }
    let expires = stamp(
        at.checked_add(time::Duration::days(1))
            .ok_or(Error::InvalidRecord)?,
    )?;
    let row = extend(
        base(&customer, &id, &stamp(at)?),
        json!({
            "customerId": customer_id,
            "accountUserId": user,
            "assurance": assurance,
            "expiresAt": expires,
            "tokenHash": digest(secret.as_bytes())
        }),
    );
    tx.insert("session", &row, None)?;
    Ok(json!({"token":format!("{id}.{secret}"), "expiresAt":expires}))
}

fn refresh<R: Repository>(
    repo: &mut R,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    mut member: V,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<V>
where
    for<'a> R::Tx<'a>: Revocation,
{
    let (_, setup) = identity_state(authority, config, &member)?;
    let mutation = &member["customerAccountLifecycle"]["password"];
    if (!mutation.is_null() && !password::settled(mutation))
        || (member["passwordSetupRequired"] == true && !setup)
    {
        member = password::recover(repo, authority, config, &member, setup, clock)?;
    } else if member["passwordSetupRequired"] != setup {
        return Err(Error::PasswordRecoveryRequired);
    }
    Ok(member)
}

/// Current member, live subject and profile from a session that is still
/// valid after all external reads. Never serialize this internal tuple.
fn authenticated_member<R: Repository>(
    repo: &mut R,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Option<(V, V, V)>>
where
    for<'a> R::Tx<'a>: Revocation,
{
    let Some(mut before) = repo.transaction(|tx| snapshot(tx, config, credential, clock()))? else {
        return Ok(None);
    };
    before.2 = refresh(repo, authority, config, before.2, &clock)?;
    let member = &before.2;
    let profile = check_profile(authority, string(&member["userId"])?)?;
    let subject = verified(authority, config, member)?;
    if repo
        .transaction(|tx| snapshot(tx, config, credential, clock()))?
        .as_ref()
        != Some(&before)
    {
        return Ok(None);
    }
    Ok(Some((before.2, subject, profile)))
}

/// Return only the public customer account fields for the session.
pub fn account_for_session<R: Repository>(
    repo: &mut R,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<V>
where
    for<'a> R::Tx<'a>: Revocation,
{
    let (member, _, profile) = authenticated_member(repo, authority, config, credential, clock)?
        .ok_or(Error::AuthenticationRequired)?;
    credentials::account_dto(&member, &profile)
}

/// Transport-neutral customer operations. The caller supplies a trusted
/// source for sign-in and passes missing or non-string fields as None.
/// No caller-selected account IDs, groups or roles are accepted.
pub enum AccountRequest<'a> {
    Read {
        credential: &'a str,
    },
    SignOut {
        credential: &'a str,
    },
    SignIn {
        source: &'a str,
        email: Option<&'a str>,
        password: Option<&'a str>,
    },
    SetPassword {
        credential: &'a str,
        password: Option<&'a str>,
    },
    ChangePassword {
        credential: &'a str,
        current: Option<&'a str>,
        next: Option<&'a str>,
    },
}

#[cfg(feature = "access")]
pub mod checkout;
#[cfg(feature = "access")]
pub mod subscription;
