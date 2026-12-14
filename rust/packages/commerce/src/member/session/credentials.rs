//! Local password operations. No passwords, salts or credential proofs
//! cross the Commerce storage boundary.
use super::*;

pub struct PasswordUpdate<'a> {
    pub user: &'a str,
    pub operation: &'a str,
    pub previous: Option<&'a str>,
    pub next: &'a str,
    pub at: OffsetDateTime,
}

/// Keep the proof opaque and single-use. Bind it to the entire credential
/// and current authorization state through the actual session insert.
pub trait PasswordAuthority: SessionAuthority {
    type Witness;
    fn verify_password(&mut self, email: &str, password: &str) -> Result<(String, Self::Witness)>;
    fn accept_password<T>(
        &mut self,
        proof: Self::Witness,
        accept: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T>;
    /// Obtain the SDK writer, verify current proof and policy, invoke prepare,
    /// then commit the password, revocations and receipt together. Never
    /// apply a prepared operation outside that writer or retry it later.
    /// The same writer must serialize with_password_authority and retain
    /// all receipts. Recovery relies on these properties.
    fn apply_password(
        &mut self,
        update: PasswordUpdate<'_>,
        prepare: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()>;
}

pub struct RateKeys<'a> {
    pub login: &'a str,
    pub change: &'a str,
}
impl Default for RateKeys<'_> {
    fn default() -> Self {
        Self {
            login: "customer_password_login",
            change: "customer_password_change",
        }
    }
}

fn limit(
    repo: &mut impl Repository,
    action: &str,
    subject: &str,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<()> {
    rate_limit(repo, action, subject, 5, time::Duration::minutes(15), clock)
}

/// Apply a deployment-scoped limit before the cost of password verification.
/// Source must come from trusted transport metadata.
pub fn login_source_limit(
    repo: &mut impl Repository,
    action: &str,
    source: &str,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<()> {
    if source.is_empty() {
        return Err(Error::AccountUnavailable);
    }
    rate_limit(repo, action, source, 30, time::Duration::minutes(1), clock)
}

fn rate_limit(
    repo: &mut impl Repository,
    action: &str,
    subject: &str,
    maximum: u64,
    duration: time::Duration,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<()> {
    if action.is_empty() {
        return Err(Error::AccountUnavailable);
    }
    let id = key(json!(["rate", action, digest(subject.as_bytes())]));
    let allowed = repo.transaction(|tx| {
        let at = clock();
        let now = stamp(at)?;
        let prior = tx.get("rate", &id)?;
        let mut window = now.clone();
        let mut count = 1;
        if let Some(row) = &prior {
            if row["ownerId"] != "system"
                || row["deploymentId"] != tx.deployment()
                || row["environment"] != "live"
                || row["id"] != id
            {
                return Err(Error::ForeignScope);
            }
            let start = string(&row["windowAt"])?;
            let opened =
                OffsetDateTime::parse(start, &Rfc3339).map_err(|_| Error::InvalidRecord)?;
            if at - opened < duration {
                window = start.to_owned();
                count = row["count"]
                    .as_u64()
                    .ok_or(Error::InvalidRecord)?
                    .saturating_add(1);
            }
        }
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":"system","environment":"live"});
        let row = extend(
            base(&scope, &id, &now),
            json!({"count":count,"windowAt":window}),
        );
        if prior.is_some() {
            tx.update("rate", &row)?
        } else {
            tx.insert("rate", &row, None)?
        }
        Ok(count <= maximum)
    })?;
    if !allowed {
        return Err(Error::RateLimited);
    }
    Ok(())
}

fn account(authority: &mut impl SessionAuthority, config: &Config<'_>, member: &V) -> Result<V> {
    verified(authority, config, member)?;
    let profile = check_profile(authority, string(&member["userId"])?)?;
    account_dto(member, &profile)
}

pub(super) fn account_dto(member: &V, profile: &V) -> Result<V> {
    let name = if profile["displayName"].is_null() {
        &profile["username"]
    } else {
        &profile["displayName"]
    };
    let name = name.as_str().ok_or(Error::AccountUnavailable)?;
    Ok(
        json!({"userId":member["userId"],"username":profile["username"],"displayName":name,
        "email":member["email"],"passwordSetupRequired":member["passwordSetupRequired"]}),
    )
}

pub struct Passwords<'a, R, A> {
    pub repo: &'a mut R,
    pub authority: &'a mut A,
    pub config: &'a Config<'a>,
    pub rates: RateKeys<'a>,
}

impl<R: Repository, A: PasswordAuthority> Passwords<'_, R, A>
where
    for<'t> R::Tx<'t>: Revocation,
{
    pub fn sign_in(
        &mut self,
        address: &str,
        password: &str,
        clock: impl Fn() -> OffsetDateTime,
        sign: impl FnOnce(&[u8]) -> String,
    ) -> Result<V> {
        if self.config.provider != "local" {
            return Err(Error::StandardSignInRequired);
        }
        if address.encode_utf16().count() > 254 || password.encode_utf16().count() > 128 {
            return Err(Error::InvalidCredentials);
        }
        let email = address
            .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
            .to_lowercase();
        limit(self.repo, self.rates.login, &email, &clock)?;
        validate_email(&email).map_err(|_| Error::InvalidCredentials)?;
        let (user, proof) = self.authority.verify_password(&email, password)?;
        let id = digest(format!("{}{}", self.config.namespace, email).as_bytes());
        let member = self
            .repo
            .transaction(|tx| find(tx, self.config, &user))?
            .ok_or(Error::InvalidCredentials)?;
        if member["id"] != id || member["email"] != email {
            return Err(Error::InvalidCredentials);
        }
        let member = refresh(self.repo, self.authority, self.config, member, &clock)?;
        self.authority.accept_password(proof, |authority| {
            if member["passwordSetupRequired"] != false {
                return Err(Error::IdentityConflict);
            }
            let dto = account(authority, self.config, &member)?;
            self.repo.transaction(|tx| {
                if find(tx, self.config, &user)?.as_ref() != Some(&member) {
                    return Err(Error::IdentityConflict);
                }
                let mut issued = create_session(
                    tx,
                    string(&member["commerceSubjectId"])?,
                    &user,
                    clock(),
                    sign,
                )?;
                issued["account"] = dto;
                Ok(issued)
            })
        })
    }

    /// None selects initial setup. Changes require the previous password.
    pub fn update(
        &mut self,
        credential: &str,
        previous: Option<&str>,
        next: &str,
        clock: impl Fn() -> OffsetDateTime,
    ) -> Result<V> {
        if self.config.provider != "local" {
            return Err(Error::StandardSignInRequired);
        }
        let auth = resolve_auth(self.repo, self.authority, self.config, credential, &clock)?
            .ok_or(Error::AuthenticationRequired)?;
        let user = string(&auth["id"])?;
        let before = self
            .repo
            .transaction(|tx| snapshot(tx, self.config, credential, clock()))?
            .ok_or(Error::AuthenticationRequired)?;
        let member = &before.2;
        if member["userId"] != user {
            return Err(Error::IdentityConflict);
        }
        let initial = previous.is_none();
        let fresh = |at: OffsetDateTime| -> Result<()> {
            if initial {
                let issued = OffsetDateTime::parse(string(&before.0["createdAt"])?, &Rfc3339)
                    .map_err(|_| Error::AuthenticationRequired)?;
                if at - issued > time::Duration::minutes(15) || issued > at {
                    return Err(Error::FreshSignInRequired);
                }
            }
            Ok(())
        };
        fresh(clock())?;
        if !(12..=128).contains(&next.encode_utf16().count())
            || previous.is_some_and(|p| p.encode_utf16().count() > 128)
        {
            return Err(Error::PasswordRequirements);
        }
        if !initial {
            limit(self.repo, self.rates.change, user, &clock)?
        }
        if member["passwordSetupRequired"] != initial {
            return Err(if initial {
                Error::PasswordAlreadySet
            } else {
                Error::PasswordSetupRequired
            });
        }
        let op = Uuid::new_v4().to_string();
        let at = clock();
        let mut prepared = member.clone();
        if prepared.get("customerAccountLifecycle").is_none() {
            prepared["customerAccountLifecycle"] = json!({"schemaVersion":1,"userId":user});
        }
        prepared["customerAccountLifecycle"]["password"] = json!({
            "id":op,"userId":user,"kind":if initial{"initial"}else{"change"},
            "sessionId":before.0["id"],"startedAt":stamp(at)?,"phase":"prepared",
            "localWriter": "atomic_receipt_v1"
        });
        let update = PasswordUpdate {
            user,
            operation: &op,
            previous,
            next,
            at,
        };
        self.authority.apply_password(update, |authority| {
            account(authority, self.config, member)?;
            self.repo.transaction(|tx| {
                let now = clock();
                fresh(now)?;
                if snapshot(tx, self.config, credential, now)?.as_ref() != Some(&before) {
                    return Err(Error::IdentityConflict);
                }
                tx.update("memberAccount", &prepared)
            })
        })?;
        let completed = refresh(self.repo, self.authority, self.config, prepared, &clock)?;
        let dto = account(self.authority, self.config, &completed)?;
        if initial {
            if self
                .repo
                .transaction(|tx| snapshot(tx, self.config, credential, clock()))?
                .is_none_or(|v| v.2 != completed)
            {
                return Err(Error::AuthenticationRequired);
            }
            Ok(dto)
        } else {
            Ok(json!({"changed":true}))
        }
    }
}
