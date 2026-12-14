//! Bind the Commerce password protocol to a scoped Cognito account.
//! Call from a blocking worker. The caller owns the tenant and cell guard.
use serde_json::Value;
use tokio::runtime::Handle;
use ubeeq_aws_identity::{Accounts, passwords::Failure};
use ubeeq_commerce::{
    Error, Result,
    member::{
        Authority,
        session::{
            SessionAuthority,
            credentials::{ManagedPasswordAuthority, PasswordUpdate, ProviderOutcome},
        },
    },
};

/// Both checks must use trusted host configuration, never request claims.
pub trait CustomerHost {
    /// Require a current, active profile and exclude elevated roles and
    /// Creator membership. Return the matching user's profile only.
    fn customer_profile(&self, user: &str) -> impl Future<Output = Result<Value>>;
    /// Verify signature, issuer, access use, expiry, client, customer scope,
    /// subject and provider username against the configured pool.
    fn verify_access(&self, token: &str, user: &str, username: &str) -> impl Future<Output = bool>;
}

pub struct CognitoAuthority<'a, H> {
    pub accounts: &'a Accounts,
    pub application: &'a str,
    pub runtime: Handle,
    pub host: &'a H,
}
impl<H: CustomerHost> Authority for CognitoAuthority<'_, H> {
    fn account(&mut self, user: &str) -> Result<Option<Value>> {
        self.runtime
            .block_on(self.accounts.get_account(user))
            .map_err(|_| Error::AccountUnavailable)
    }
    fn subject(&mut self, user: &str) -> Result<Option<Value>> {
        self.runtime
            .block_on(self.accounts.get_authorization_subject(user))
            .map_err(|_| Error::AccountUnavailable)
    }
    fn profile(&mut self, user: &str) -> Result<Option<Value>> {
        let profile = self.runtime.block_on(self.host.customer_profile(user))?;
        if profile["userId"] != user {
            return Err(Error::AccountUnavailable);
        }
        if profile["status"] == "inactive" {
            return Err(Error::AccountInactive);
        }
        Ok(Some(profile))
    }
    fn create_profile_if_absent(&mut self, _: &Value) -> Result<Value> {
        Err(Error::AccountUnavailable)
    }
}
impl<H: CustomerHost> SessionAuthority for CognitoAuthority<'_, H> {
    fn with_password_authority<T>(
        &mut self,
        user: &str,
        accept: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.profile(user)?;
        let result = accept(self)?;
        self.profile(user)?;
        Ok(result)
    }
    fn ordinary_customer(&mut self, user: &str) -> Result<bool> {
        self.profile(user).map(|_| true)
    }
    fn current_identity(&mut self, user: &str) -> Result<Option<Value>> {
        self.runtime
            .block_on(self.accounts.current_customer(self.application, user))
            .map_err(|_| Error::AccountUnavailable)
    }
}
fn failure(error: Failure) -> Error {
    match error {
        Failure::Unavailable => Error::AccountUnavailable,
        Failure::StandardSignInRequired => Error::StandardSignInRequired,
        Failure::AlreadySet => Error::PasswordAlreadySet,
        Failure::InvalidCredentials => Error::InvalidCredentials,
        Failure::Requirements => Error::PasswordRequirements,
        Failure::Unknown => Error::PasswordRecoveryRequired,
    }
}
impl<H: CustomerHost> ManagedPasswordAuthority for CognitoAuthority<'_, H> {
    fn apply_managed_password(
        &mut self,
        update: PasswordUpdate<'_>,
        accept: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<ProviderOutcome> {
        let host = self.host;
        let accounts = self.accounts;
        let permit = self
            .runtime
            .block_on(accounts.prepare_password(
                self.application,
                update.user,
                update.operation,
                update.previous,
                update.next,
                async |token, user, username| host.verify_access(token, user, username).await,
            ))
            .map_err(failure)?;
        accept(self)?;
        Ok(outcome(self.runtime.block_on(permit.send())))
    }
}
fn outcome(result: std::result::Result<Value, Failure>) -> ProviderOutcome {
    match result {
        Ok(receipt) => ProviderOutcome::Applied(receipt),
        Err(Failure::Unknown | Failure::Unavailable) => ProviderOutcome::Unknown,
        Err(error) => ProviderOutcome::Rejected(failure(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_ambiguous_provider_outcomes() {
        for failure in [Failure::Unknown, Failure::Unavailable] {
            assert!(matches!(outcome(Err(failure)), ProviderOutcome::Unknown));
        }
        assert!(matches!(
            outcome(Err(Failure::Requirements)),
            ProviderOutcome::Rejected(Error::PasswordRequirements)
        ));
        assert!(matches!(
            outcome(Err(Failure::InvalidCredentials)),
            ProviderOutcome::Rejected(Error::InvalidCredentials)
        ));
        let receipt = serde_json::json!({"operationId":"op"});
        assert!(
            matches!(outcome(Ok(receipt.clone())),ProviderOutcome::Applied(value) if value==receipt)
        );
    }
}

/// Optional registration policy for hosts supporting verified-email links.
pub trait RegistrationHost: CustomerHost {
    /// Check roles and membership even if the user has no profile yet.
    fn may_register(&self, user: &str) -> impl Future<Output = Result<()>>;
    /// Conditional insert only. Preserve existing profiles and reservations.
    fn initialize_profile(&self, profile: &Value) -> impl Future<Output = Result<()>>;
}

impl<H: RegistrationHost> ubeeq_commerce::member::session::email::Registration
    for CognitoAuthority<'_, H>
{
    fn provision_verified_email(&mut self, address: &str) -> Result<Value> {
        self.runtime
            .block_on(
                self.accounts
                    .provision_verified_email(self.application, address),
            )
            .map_err(|_| Error::AccountUnavailable)
    }
    fn may_register(&mut self, user: &str) -> Result<()> {
        self.runtime.block_on(self.host.may_register(user))
    }
    fn initialize_profile(&mut self, profile: &Value) -> Result<()> {
        self.runtime.block_on(self.host.initialize_profile(profile))
    }
}
