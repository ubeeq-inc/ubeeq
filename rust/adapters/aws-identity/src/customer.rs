//! Provider evidence for customer-only Commerce sessions.
use super::*;
fn unavailable() -> Error {
    Error {
        name: "CustomerIdentityError".into(),
        message: "Current Cognito customer account evidence is unavailable.".into(),
    }
}
fn scope_name(s: &Value) -> bool {
    matches!(s.as_str(), Some("account_scope" | "custom:account_scope"))
}
fn email(value: &str) -> Result<String> {
    if value.encode_utf16().count() > 254 {
        return Err(unavailable());
    }
    let address = value.trim_matches(js_space).to_lowercase();
    let valid = address.match_indices('@').any(|(pos, _)| {
        pos > 0
            && address[pos + 1..]
                .match_indices('.')
                .any(|(dot, _)| dot > 0 && pos + dot + 2 < address.len())
    });
    if address.chars().any(js_space) || !valid {
        return Err(unavailable());
    }
    Ok(address)
}
impl Accounts {
    /// Verify the entire pool, including clients other than the one used here.
    pub async fn verify_customer_configuration(&self, application: &str) -> Result<()> {
        if self.pool.is_empty() || application.is_empty() {
            return Err(unavailable());
        }
        let response = native::pool_configuration(&self.client, &self.pool)
            .await
            .map_err(|_| unavailable())?;
        let pool = &response["UserPool"];
        let mut scopes = pool["SchemaAttributes"]
            .as_array()
            .ok_or_else(unavailable)?
            .iter()
            .filter(|v| scope_name(&v["Name"]));
        let claims = &pool["LambdaConfig"]["PreTokenGenerationConfig"];
        if scopes.next().ok_or_else(unavailable)?["AttributeDataType"] != "String"
            || scopes.next().is_some()
            || !matches!(claims["LambdaVersion"].as_str(), Some("V2_0" | "V3_0"))
            || !claims["LambdaArn"].as_str().is_some_and(|s| !s.is_empty())
        {
            return Err(unavailable());
        }
        let mut seen = HashSet::<String>::new();
        let mut cursors = HashSet::new();
        let mut token = None;
        loop {
            let page = native::clients(&self.client, &self.pool, token)
                .await
                .map_err(|_| unavailable())?;
            for entry in page["UserPoolClients"].as_array().ok_or_else(unavailable)? {
                let id = entry["ClientId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(unavailable)?;
                if !seen.insert(id.into()) {
                    return Err(unavailable());
                }
                let app = native::application(&self.client, &self.pool, id)
                    .await
                    .map_err(|_| unavailable())?;
                let writes = app["UserPoolClient"]["WriteAttributes"]
                    .as_array()
                    .ok_or_else(unavailable)?;
                if writes
                    .iter()
                    .any(|name| !name.is_string() || scope_name(name))
                {
                    return Err(unavailable());
                }
            }
            token = next_token(&page, "NextToken", &mut cursors).map_err(|_| unavailable())?;
            if token.is_none() {
                break;
            }
        }
        if !seen.contains(application) {
            return Err(unavailable());
        }
        Ok(())
    }

    /// Internal customer evidence. The host must still check the Commerce
    /// session, profile and current membership before returning any account.
    pub async fn current_customer(&self, application: &str, id: &str) -> Result<Option<Value>> {
        self.verify_customer_configuration(application).await?;
        let user = match self.mode {
            SubjectIdMode::CanonicalSub => self.canonical_user(id).await,
            SubjectIdMode::LegacyUsername => match self.user(id).await {
                Ok(None) => self.canonical_user(id).await,
                result => result,
            },
        }
        .map_err(|_| unavailable())?;
        let Some(user) = user else { return Ok(None) };
        let value = user.value;
        let username = value["Username"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(unavailable)?;
        let enabled = value["Enabled"].as_bool().ok_or_else(unavailable)?;
        let attrs = value["UserAttributes"].as_array().ok_or_else(unavailable)?;
        let attribute = |name: &str| -> Result<Option<&str>> {
            let mut found = attrs.iter().filter(|v| v["Name"] == name);
            let first = found
                .next()
                .map(|v| v["Value"].as_str().ok_or_else(unavailable))
                .transpose()?;
            if found.next().is_some() {
                return Err(unavailable());
            }
            Ok(first)
        };
        let sub = attribute("sub")?.ok_or_else(unavailable)?;
        let address = email(attribute("email")?.ok_or_else(unavailable)?)?;
        let verified = attribute("email_verified")?.ok_or_else(unavailable)? == "true";
        let scope = attribute("custom:account_scope")?.unwrap_or("creator_operator");
        if !matches!(scope, "customer_account" | "creator_operator") {
            return Err(unavailable());
        }
        let expected =
            if scope == "customer_account" || matches!(self.mode, SubjectIdMode::CanonicalSub) {
                sub
            } else {
                username
            };
        if expected != id {
            return Err(unavailable());
        }
        let (account, subject) =
            tokio::join!(self.get_account(id), self.get_authorization_subject(id));
        let account = account?
            .filter(|a| a["subjectId"] == id)
            .ok_or_else(unavailable)?;
        let subject = subject?.unwrap_or(Value::Null);
        let mfa = value
            .get("UserMFASettingList")
            .map(|v| v.as_array().ok_or_else(unavailable))
            .transpose()?
            .is_some_and(|v| !v.is_empty());
        let standard = !enabled
            || !verified
            || scope != "customer_account"
            || mfa
            || !matches!(
                value["UserStatus"].as_str(),
                Some("CONFIRMED" | "FORCE_CHANGE_PASSWORD")
            )
            || subject["id"] != id
            || subject["accountScope"] != "customer_account"
            || subject["roles"].as_array().is_none_or(|roles| {
                roles.iter().any(|r| {
                    matches!(
                        r.as_str(),
                        Some(
                            "Admins"
                                | "admin"
                                | "Creators"
                                | "creator"
                                | "Contributors"
                                | "contributor"
                                | "Artists"
                        )
                    )
                })
            });
        Ok(Some(
            json!({"userId":id,"email":address,"emailVerified":verified,"accountScope":scope,"provider":"cognito","providerUsername":username,"account":account,"passwordSetupRequired":value["UserStatus"]=="FORCE_CHANGE_PASSWORD","standardSignInRequired":standard}),
        ))
    }
}

impl Accounts {
    /// Look up a normalized address and verify the canonical customer again by
    /// subject. Never link a different alias or adopt an operator identity.
    async fn by_verified_email(&self, application: &str, address: &str) -> Result<Option<Value>> {
        let Some(user) = self.user(address).await.map_err(|_| unavailable())? else {
            return Ok(None);
        };
        let attrs = user.value["UserAttributes"]
            .as_array()
            .ok_or_else(unavailable)?;
        let mut ids = attrs.iter().filter(|a| a["Name"] == "sub");
        let id = ids
            .next()
            .and_then(|a| a["Value"].as_str())
            .filter(|v| !v.is_empty())
            .ok_or_else(unavailable)?;
        if ids.next().is_some() {
            return Err(unavailable());
        }
        let identity = self
            .current_customer(application, id)
            .await?
            .ok_or_else(unavailable)?;
        if identity["providerUsername"] != user.value["Username"] || identity["email"] != address {
            return Err(unavailable());
        }
        Ok(Some(identity))
    }

    /// The caller must prove mailbox ownership before invoking this operation.
    /// Supply the tenant's trusted pool client. No invitation is sent. An
    /// uncertain creation is reconciled by reading the same username.
    pub async fn provision_verified_email(
        &self,
        application: &str,
        verified_email: &str,
    ) -> Result<Value> {
        use aws_sdk_cognitoidentityprovider::{
            config::{Builder, retry::RetryConfig},
            types::{AttributeType, MessageActionType},
        };
        use ring::rand::{SecureRandom, SystemRandom};
        let address = email(verified_email)?;
        self.verify_customer_configuration(application).await?;
        if let Some(identity) = self.by_verified_email(application, &address).await? {
            return Ok(identity);
        }
        let mut random = [0u8; 32];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| unavailable())?;
        let mut temporary = String::with_capacity(68);
        for byte in random {
            use std::fmt::Write;
            write!(temporary, "{byte:02x}").map_err(|_| unavailable())?;
        }
        temporary.push_str("aA1!");
        let mut create = self
            .client
            .admin_create_user()
            .user_pool_id(&self.pool)
            .username(&address)
            .message_action(MessageActionType::Suppress)
            .temporary_password(temporary);
        for (name, value) in [
            ("email", address.as_str()),
            ("email_verified", "true"),
            ("custom:account_scope", "customer_account"),
        ] {
            create = create.user_attributes(
                AttributeType::builder()
                    .name(name)
                    .value(value)
                    .build()
                    .map_err(|_| unavailable())?,
            );
        }
        // Never retry creation inside the SDK. A conflict or lost acknowledgement
        // is acceptable only if the current subject can be independently proven.
        let result = create
            .customize()
            .config_override(
                Builder::new().retry_config(RetryConfig::standard().with_max_attempts(1)),
            )
            .send()
            .await;
        let identity = self
            .by_verified_email(application, &address)
            .await?
            .ok_or_else(unavailable)?;
        if let Ok(created) = result
            && let Some(name) = created.user().and_then(|u| u.username())
            && identity["providerUsername"] != name
        {
            return Err(unavailable());
        }
        Ok(identity)
    }
}
