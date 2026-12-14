//! Local and managed password operations. No passwords, salts or credential proofs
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

/// A timeout or unrecognized provider response must be Unknown. Only an
/// explicit rejection proving the password was unchanged is retryable.
pub enum ProviderOutcome {
    Applied(V),
    Rejected(Error),
    Unknown,
}

/// Perform provider authentication first. Invoke accept immediately before
/// sending the single mutation, aborting if it fails. Never retry the write.
/// An error after acceptance is treated as an ambiguous outcome.
pub trait ManagedPasswordAuthority: SessionAuthority {
    fn apply_managed_password(
        &mut self,
        update: PasswordUpdate<'_>,
        accept: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<ProviderOutcome>;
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

pub(super) fn rate_limit(
    repo: &mut impl Repository,
    action: &str,
    subject: &str,
    maximum: u64,
    duration: time::Duration,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<()> {
    scoped_limit(
        repo,
        action,
        &digest(subject.as_bytes()),
        maximum,
        duration,
        clock,
    )
}

pub(super) fn scoped_limit(
    repo: &mut impl Repository,
    action: &str,
    subject: &str,
    maximum: u64,
    duration: time::Duration,
    clock: &impl Fn() -> OffsetDateTime,
) -> Result<()> {
    let allowed =
        repo.transaction(|tx| count_attempt(tx, action, subject, maximum, duration, clock()))?;
    if !allowed {
        return Err(Error::RateLimited);
    }
    Ok(())
}

pub(crate) fn count_attempt(
    tx: &impl Transaction,
    action: &str,
    subject: &str,
    maximum: u64,
    duration: time::Duration,
    at: OffsetDateTime,
) -> Result<bool> {
    if action.is_empty() || subject.is_empty() {
        return Err(Error::AccountUnavailable);
    }
    let id = key(json!(["rate", action, subject]));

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
        let opened = OffsetDateTime::parse(start, &Rfc3339).map_err(|_| Error::InvalidRecord)?;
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
        self.update_with(
            credential,
            previous,
            next,
            clock,
            "local",
            |a, update, prepare| {
                a.apply_password(update, prepare)?;
                Ok(None)
            },
        )
    }
}

impl<R: Repository, A: ManagedPasswordAuthority> Passwords<'_, R, A>
where
    for<'t> R::Tx<'t>: Revocation,
{
    pub fn update_managed(
        &mut self,
        credential: &str,
        previous: Option<&str>,
        next: &str,
        clock: impl Fn() -> OffsetDateTime,
    ) -> Result<V> {
        self.update_with(
            credential,
            previous,
            next,
            clock,
            "cognito",
            |a, update, prepare| a.apply_managed_password(update, prepare).map(Some),
        )
    }
}

impl<R: Repository, A: SessionAuthority> Passwords<'_, R, A>
where
    for<'t> R::Tx<'t>: Revocation,
{
    fn update_with(
        &mut self,
        credential: &str,
        previous: Option<&str>,
        next: &str,
        clock: impl Fn() -> OffsetDateTime,
        provider: &str,
        apply: impl FnOnce(
            &mut A,
            PasswordUpdate<'_>,
            &mut dyn FnMut(&mut A) -> Result<()>,
        ) -> Result<Option<ProviderOutcome>>,
    ) -> Result<V> {
        if self.config.provider != provider {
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
            "sessionId":before.0["id"],"startedAt":stamp(at)?,"phase":"prepared"
        });
        if provider == "local" {
            prepared["customerAccountLifecycle"]["password"]["localWriter"] =
                json!("atomic_receipt_v1");
        }
        let update = PasswordUpdate {
            user,
            operation: &op,
            previous,
            next,
            at,
        };
        let mut prepared_saved = false;
        let mut accepted = false;
        let outcome = apply(self.authority, update, &mut |authority| {
            if prepared_saved {
                return Err(Error::IdentityConflict);
            }

            account(authority, self.config, member)?;
            self.repo.transaction(|tx| {
                let now = clock();
                fresh(now)?;
                if snapshot(tx, self.config, credential, now)?.as_ref() != Some(&before) {
                    return Err(Error::IdentityConflict);
                }
                tx.update("memberAccount", &prepared)
            })?;
            prepared_saved = true;
            if provider == "cognito" {
                // A slow snapshot publication can cross a role revocation,
                // sign-out or expiry. Recheck before authorizing the write.
                account(authority, self.config, member)?;
                self.repo.transaction(|tx| {
                    let now = clock();
                    fresh(now)?;
                    let current = snapshot(tx, self.config, credential, now)?
                        .ok_or(Error::AuthenticationRequired)?;
                    if current.0 != before.0 || current.1 != before.1 || current.2 != prepared {
                        return Err(Error::IdentityConflict);
                    }
                    Ok(())
                })?;
            }
            accepted = true;
            Ok(())
        });
        if provider == "local" {
            outcome?;
        } else if !prepared_saved {
            return Err(outcome.err().unwrap_or(Error::PasswordRecoveryRequired));
        } else {
            let mut saved = prepared.clone();
            let mutation = &mut saved["customerAccountLifecycle"]["password"];
            let failure = match outcome {
                Ok(Some(ProviderOutcome::Applied(receipt))) => {
                    mutation["effect"] = receipt;
                    password::evidence(self.authority, &prepared, mutation)?;
                    mutation["phase"] = json!("applied");
                    None
                }
                Err(error) if !accepted => {
                    mutation["phase"] = json!("not_applied");
                    Some(error)
                }
                Ok(Some(ProviderOutcome::Rejected(error))) => {
                    mutation["phase"] = json!("not_applied");
                    Some(error)
                }
                _ => {
                    mutation["phase"] = json!("unknown");
                    Some(Error::PasswordRecoveryRequired)
                }
            };
            saved["updatedAt"] = json!(stamp(clock())?);
            // Only the receipt write may be retried on a known snapshot
            // conflict. The provider operation is never replayed.
            for attempt in 1..=8 {
                match self.repo.transaction(|tx| {
                    if find(tx, self.config, user)?.as_ref() != Some(&prepared) {
                        return Err(Error::IdentityConflict);
                    }
                    tx.update("memberAccount", &saved)
                }) {
                    Err(Error::StaleRevision) if attempt < 8 => continue,
                    result => {
                        result?;
                        break;
                    }
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
            prepared = saved;
        }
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
