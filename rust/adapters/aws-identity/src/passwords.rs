//! Provider password writes. The host supplies the trusted access-token
//! verifier and durably accepts the operation before consuming the permit.
use crate::Accounts;
use aws_sdk_cognitoidentityprovider::{
    config::{Builder, retry::RetryConfig},
    types::AuthFlowType,
};
use aws_types::request_id::RequestId;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    StandardSignInRequired,
    AlreadySet,
    InvalidCredentials,
    Requirements,
    Unknown,
}

fn once() -> Builder {
    Builder::new().retry_config(RetryConfig::standard().with_max_attempts(1))
}

/// Intentionally neither Clone nor Debug. Never persist or log a permit.
#[must_use]
pub struct PasswordWrite<'a> {
    accounts: &'a Accounts,
    user: &'a str,
    username: String,
    operation: &'a str,
    previous: Option<(&'a str, String)>,
    next: &'a str,
}
impl Accounts {
    /// The verifier must check signature, expiry, issuer, app client, access
    /// token use and customer scope, and bind the token to this sub and username.
    pub async fn prepare_password<'a>(
        &'a self,
        application: &str,
        user: &'a str,
        operation: &'a str,
        previous: Option<&'a str>,
        next: &'a str,
        verify: impl AsyncFn(&str, &str, &str) -> bool,
    ) -> Result<PasswordWrite<'a>, Failure> {
        if operation.is_empty() || user.is_empty() {
            return Err(Failure::Unavailable);
        }
        if !(12..=128).contains(&next.encode_utf16().count())
            || previous.is_some_and(|p| p.encode_utf16().count() > 128)
        {
            return Err(Failure::Requirements);
        }
        let identity = self
            .current_customer(application, user)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::StandardSignInRequired)?;
        if identity["account"]["status"] != "active"
            || identity["standardSignInRequired"] != false
            || identity["accountScope"] != "customer_account"
        {
            return Err(Failure::StandardSignInRequired);
        }
        let username = identity["providerUsername"]
            .as_str()
            .ok_or(Failure::Unavailable)?
            .to_owned();
        let previous = if let Some(password) = previous {
            if identity["passwordSetupRequired"] != false {
                return Err(Failure::StandardSignInRequired);
            }
            let auth = self
                .client
                .initiate_auth()
                .client_id(application)
                .auth_flow(AuthFlowType::UserPasswordAuth)
                .auth_parameters("USERNAME", &username)
                .auth_parameters("PASSWORD", password)
                .customize()
                .config_override(once())
                .send()
                .await
                .map_err(|e| {
                    if e.as_service_error()
                        .is_some_and(|e| e.is_not_authorized_exception())
                    {
                        Failure::InvalidCredentials
                    } else {
                        Failure::Unavailable
                    }
                })?;
            if auth.challenge_name().is_some() {
                return Err(Failure::StandardSignInRequired);
            }
            let token = auth
                .authentication_result()
                .and_then(|r| r.access_token())
                .filter(|t| !t.is_empty())
                .ok_or(Failure::StandardSignInRequired)?;
            if !verify(token, user, &username).await {
                return Err(Failure::Unavailable);
            }
            let live = self
                .client
                .get_user()
                .access_token(token)
                .send()
                .await
                .map_err(|_| Failure::Unavailable)?;
            let matches = |name: &str, value: &str| {
                let mut attrs = live.user_attributes().iter().filter(|a| a.name() == name);
                attrs.next().and_then(|a| a.value()) == Some(value) && attrs.next().is_none()
            };
            if live.username() != username
                || !matches("sub", user)
                || !matches("custom:account_scope", "customer_account")
            {
                return Err(Failure::Unavailable);
            }
            Some((password, token.to_owned()))
        } else {
            if identity["passwordSetupRequired"] != true {
                return Err(Failure::AlreadySet);
            }
            None
        };
        Ok(PasswordWrite {
            accounts: self,
            user,
            username,
            operation,
            previous,
            next,
        })
    }
}
impl PasswordWrite<'_> {
    /// Consume once following durable acceptance. An unknown outcome must be
    /// reconciled, never retried from this operation.
    pub async fn send(self) -> Result<Value, Failure> {
        let client = &self.accounts.client;
        let (kind, request) = if let Some((password, token)) = self.previous {
            let result = client
                .change_password()
                .access_token(token)
                .previous_password(password)
                .proposed_password(self.next)
                .customize()
                .config_override(once())
                .send()
                .await
                .map_err(|e| match e.as_service_error() {
                    Some(e) if e.is_invalid_password_exception() => Failure::Requirements,
                    Some(e) if e.is_not_authorized_exception() => Failure::InvalidCredentials,
                    _ => Failure::Unknown,
                })?;
            ("change", result.request_id().map(str::to_owned))
        } else {
            let result = client
                .admin_set_user_password()
                .user_pool_id(&self.accounts.pool)
                .username(self.username)
                .password(self.next)
                .permanent(true)
                .customize()
                .config_override(once())
                .send()
                .await
                .map_err(|e| {
                    if e.as_service_error()
                        .is_some_and(|e| e.is_invalid_password_exception())
                    {
                        Failure::Requirements
                    } else {
                        Failure::Unknown
                    }
                })?;
            ("initial", result.request_id().map(str::to_owned))
        };
        let at = time::OffsetDateTime::now_utc()
            .format(&time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
            ))
            .map_err(|_| Failure::Unknown)?;
        let mut effect = json!({"schemaVersion":1,"provider":"cognito","userId":self.user,"operationId":self.operation,"kind":kind,"appliedAt":at});
        if let Some(id) = request.filter(|v| !v.is_empty()) {
            effect["providerRequestId"] = json!(id);
        }
        Ok(effect)
    }
}
