//! Start a login or preview its public destination. Neither operation provisions
//! an identity. Delivery workers derive the proof from the login ID.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub enum LoginError {
    InvalidReturnPath,
    Ineligible,
    Commerce(Error),
}

impl From<Error> for LoginError {
    fn from(error: Error) -> Self {
        Self::Commerce(error)
    }
}

/// Use the same deployment HMAC-SHA256 signer as redemption. Only a digest of
/// its unpadded base64url output is persisted.
pub fn begin(
    repo: &mut impl Repository,
    address: &str,
    return_to: Option<&V>,
    clock: impl Fn() -> OffsetDateTime,
    sign: impl FnOnce(&[u8]) -> String,
) -> std::result::Result<V, LoginError> {
    let path = destination(return_to).map_err(|_| LoginError::InvalidReturnPath)?;
    validate_email(address)?;
    let email = address.to_lowercase();
    credentials::rate_limit(
        repo,
        "email_login",
        &email,
        5,
        time::Duration::hours(1),
        &clock,
    )?;
    repo.transaction(|tx| {
        let mut subject = None;
        for customer in tx.list("customer")? {
            if !customer["erasedAt"].is_null() ||
                !array(&customer["verifiedEmails"])?.iter().any(|v| v == &email) { continue; }
            let id = string(&customer["subjectId"])?;
            if customer["deploymentId"] != tx.deployment() || customer["environment"] != "live"
                || customer["id"] != key(json!(["customer", id])) || customer["ownerId"] != customer["id"] {
                return Err(Error::ForeignScope);
            }
            if subject.replace(id.to_owned()).is_some() {
                // Do not choose between existing accounts or reveal ambiguity.
                return Ok(());
            }
        }
        let subject = subject.unwrap_or_else(|| format!("customer-{}", Uuid::new_v4()));
        let at = clock();
        let now = stamp(at)?;
        let expires = stamp(at.checked_add(time::Duration::minutes(15)).ok_or(Error::InvalidRecord)?)?;
        let id = Uuid::new_v4().to_string();
        let secret = sign(json!([tx.deployment(), "login", id]).to_string().as_bytes());
        if secret.len() != 43 || !secret.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)) {
            return Err(Error::AccountUnavailable);
        }
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":"customer-auth","environment":"live"});
        let mut login = extend(base(&scope, &id, &now), json!({
            "subjectId":subject,"email":email,"tokenHash":digest(secret.as_bytes()),"expiresAt":expires
        }));
        if let Some(path) = path { login["returnPath"] = json!(path); }
        tx.insert("login", &login, None)?;
        let job = extend(base(&scope, &Uuid::new_v4().to_string(), &now), json!({
            "kind":"login_email","referenceId":id,"state":"pending","attempts":0,"dueAt":now
        }));
        tx.insert("job", &job, None)
    })?;
    Ok(json!({"queued":true}))
}

/// Return only public destination copy. The host applies storefront scope and
/// offer policy outside the transaction. Never expose a superseded version.
pub fn context(
    repo: &mut impl Repository,
    id: &str,
    token: &str,
    clock: impl Fn() -> OffsetDateTime,
    eligible: impl FnOnce(&str, &str) -> bool,
    visible: impl Fn(&V) -> bool,
) -> std::result::Result<V, LoginError> {
    let login = repo.transaction(|tx| proof(tx, id, token, clock()))?;
    let Some(path) =
        destination(login.get("returnPath")).map_err(|_| LoginError::InvalidReturnPath)?
    else {
        return Ok(json!({}));
    };
    let url = url::Url::parse(&format!("https://commerce.invalid{path}"))
        .map_err(|_| LoginError::InvalidReturnPath)?;
    let Some((owner, slug)) = url
        .path()
        .strip_prefix("/buy/")
        .and_then(|v| v.split_once('/'))
    else {
        return Ok(json!({}));
    };
    let environment = if url
        .query_pairs()
        .any(|(k, v)| k == "environment" && v == "sandbox")
    {
        "sandbox"
    } else {
        "live"
    };
    if !eligible(owner, environment) {
        return Err(LoginError::Ineligible);
    }
    let offers = repo.transaction(|tx| {
        let mut latest = std::collections::BTreeMap::<String, (u64, V)>::new();
        for offer in tx.list("offer")? {
            if offer["deploymentId"] != tx.deployment()
                || offer["ownerId"] != owner
                || offer["environment"] != environment
            {
                continue;
            }
            let key = string(&offer["offerId"])?.to_owned();
            let version = offer["version"].as_u64().ok_or(Error::InvalidRecord)?;
            if latest.get(&key).is_none_or(|(v, _)| *v < version) {
                latest.insert(key, (version, offer));
            }
        }
        Ok(latest)
    })?;
    for (_, offer) in offers.values() {
        if offer["published"] == true && offer["slug"] == slug && visible(offer) {
            let title = string(&offer["title"])?;
            repo.transaction(|tx| {
                if proof(tx, id, token, clock())? != login {
                    return Err(Error::InvalidCredentials);
                }
                Ok(())
            })?;
            return Ok(json!({"collectionTitle":title}));
        }
    }
    Ok(json!({}))
}
