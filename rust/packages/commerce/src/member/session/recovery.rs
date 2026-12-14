//! Recovery proofs belong to a customer. Purchase claims are bearer proofs
//! that additionally require the exact verified buyer address.
use super::*;
use crate::delivery::{queue, queue_roles};
use time::Duration;

/// Construct only from current authenticated host evidence. Standard subjects
/// come from member::resolve. A member credential is rechecked at commit.
pub enum Actor<'a> {
    Standard { user: &'a str, subject: &'a str },
    Member { user: &'a str, credential: &'a str },
}

pub enum Command {
    Begin(String),
    Verify { id: String, token: String },
    RecoverClaims,
    Claim { id: String, token: String },
}

impl Actor<'_> {
    pub(super) fn customer(
        &self,
        tx: &impl Transaction,
        config: &Config<'_>,
        at: OffsetDateTime,
        expected: Option<&str>,
    ) -> Result<V> {
        let subject = self.subject(tx, config, at)?;
        if expected.is_some_and(|s| s != subject) {
            return Err(Error::IdentityConflict);
        }
        let row = customer(tx, &subject, &stamp(at)?)?;
        let user = match self {
            Self::Member { user, .. } | Self::Standard { user, .. } => *user,
        };
        if !row["accountUserId"].is_null() && row["accountUserId"] != user {
            return Err(Error::IdentityConflict);
        }
        Ok(row)
    }
    pub(super) fn subject(
        &self,
        tx: &impl Transaction,
        config: &Config<'_>,
        at: OffsetDateTime,
    ) -> Result<String> {
        match self {
            Self::Member { user, credential } => {
                binding::account_binding(tx, config, credential, at)?
                    .filter(|binding| binding.user_id == *user)
                    .map(|binding| binding.subject_id)
                    .ok_or(Error::AuthenticationRequired)
            }
            Self::Standard { user, subject } => {
                if user.is_empty() || subject.is_empty() {
                    return Err(Error::AuthenticationRequired);
                }
                match find(tx, config, user)? {
                    Some(member)
                        if member["commerceSubjectId"] == *subject
                            && member["provider"] == config.provider
                            && !intent(&member)?.is_some_and(|b| b["phase"] == "pending") => {}
                    None if user == subject => {}
                    _ => return Err(Error::IdentityConflict),
                }
                Ok(subject.to_string())
            }
        }
    }
}

fn proof(
    tx: &impl Transaction,
    kind: &str,
    id: &str,
    token: &str,
    at: OffsetDateTime,
) -> Result<V> {
    let row = tx.get(kind, id)?.ok_or(Error::InvalidCredentials)?;
    if id.is_empty()
        || token.is_empty()
        || row["id"] != id
        || row["deploymentId"] != tx.deployment()
        || !row["consumedAt"].is_null()
        || OffsetDateTime::parse(string(&row["expiresAt"])?, &Rfc3339)
            .map_err(|_| Error::InvalidRecord)?
            <= at
        || !bool::from(
            string(&row["tokenHash"])?
                .as_bytes()
                .ct_eq(digest(token.as_bytes()).as_bytes()),
        )
    {
        return Err(Error::InvalidCredentials);
    }
    validate_email(string(&row["email"])?)?;
    Ok(row)
}

pub(crate) fn issue_claim(
    tx: &impl Transaction,
    purchase: &V,
    at: OffsetDateTime,
    sign: &dyn Fn(&[u8]) -> String,
) -> Result<()> {
    if purchase["deploymentId"] != tx.deployment()
        || !purchase["customerId"].is_null()
        || purchase["state"] != "active"
    {
        return Err(Error::ForeignScope);
    }
    let now = stamp(at)?;
    let address = string(&purchase["buyerEmail"])?;
    validate_email(address)?;
    for mut old in tx.list("claim")? {
        if old["purchaseId"] == purchase["id"] && old["consumedAt"].is_null() {
            if !same(&old, purchase) {
                return Err(Error::ForeignScope);
            }
            old["consumedAt"] = json!(now);
            tx.update("claim", &old)?;
        }
    }
    issue(tx, Some(purchase), purchase, address, at, sign)?;
    Ok(())
}

fn issue(
    tx: &impl Transaction,
    purchase: Option<&V>,
    customer: &V,
    email: &str,
    at: OffsetDateTime,
    sign: &dyn Fn(&[u8]) -> String,
) -> Result<()> {
    let scope = purchase.unwrap_or(customer);
    let claim = purchase.is_some();
    let (purpose, kind, job, hours) = if claim {
        ("claim", "claim", "claim_email", 24)
    } else {
        ("email", "emailProof", "verify_email", 1)
    };
    let id = Uuid::new_v4().to_string();
    let secret = sign(json!([tx.deployment(), purpose, id]).to_string().as_bytes());
    if secret.len() != 43
        || !secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::AccountUnavailable);
    }
    let now = stamp(at)?;
    let expiry = stamp(
        at.checked_add(Duration::hours(hours))
            .ok_or(Error::InvalidRecord)?,
    )?;
    let mut row = extend(
        base(scope, &id, &now),
        json!({
            "email":email,"tokenHash":digest(secret.as_bytes()),"expiresAt":expiry
        }),
    );
    if claim {
        row["purchaseId"] = scope["id"].clone();
    } else {
        row["customerId"] = customer["id"].clone();
        row["ownerId"] = customer["subjectId"].clone();
    }
    tx.insert(kind, &row, None)?;
    queue(tx, scope, job, &id, &Uuid::new_v4().to_string(), &now)
}

fn audit(tx: &impl Transaction, purchase: &V, actor: &str, action: &str, now: &str) -> Result<()> {
    let row = extend(
        base(purchase, &Uuid::new_v4().to_string(), now),
        json!({
            "actorId":actor,"action":action,"resourceId":purchase["id"]
        }),
    );
    tx.insert("audit", &row, None)
}

/// Keep the rate charge even on proof denial. InvalidCredentials denotes an
/// invalid or consumed proof. InvalidEmail on Claim requires email verification.
pub fn execute(
    repo: &mut impl Repository,
    config: &Config<'_>,
    actor: Actor<'_>,
    command: Command,
    clock: impl Fn() -> OffsetDateTime,
    sign: impl Fn(&[u8]) -> String,
) -> Result<V> {
    let subject = repo.transaction(|tx| actor.subject(tx, config, clock()))?;
    let (action, limit) = match &command {
        Command::Begin(address) => {
            validate_email(address)?;
            ("verify_email", 5)
        }
        Command::Verify { .. } => ("email_redeem", 10),
        Command::Claim { .. } => ("claim", 10),
        Command::RecoverClaims => ("customer_claim_resend", 3),
    };
    credentials::scoped_limit(repo, action, &subject, limit, Duration::hours(1), &clock)?;
    repo.transaction(|tx| {
        let at = clock();
        let now = stamp(at)?;
        let mut customer = actor.customer(tx, config, at, Some(&subject))?;
        let id = string(&customer["id"])?;
        match command {
            Command::Begin(address) => {
                issue(tx, None, &customer, &address.to_lowercase(), at, &sign)?;
                Ok(json!({"queued":true}))
            }
            Command::Verify { id: link, token } => {
                let mut row = proof(tx, "emailProof", &link, &token, at)?;
                if row["ownerId"] != subject
                    || row["environment"] != "live"
                    || row["customerId"] != id
                {
                    return Err(Error::InvalidCredentials);
                }
                row["consumedAt"] = json!(now);
                tx.update("emailProof", &row)?;
                let emails = customer["verifiedEmails"]
                    .as_array_mut()
                    .ok_or(Error::InvalidRecord)?;
                if !emails.contains(&row["email"]) {
                    emails.push(row["email"].clone());
                }
                tx.update("customer", &customer)?;
                Ok(json!({"verified":true}))
            }
            Command::RecoverClaims => {
                let emails = array(&customer["verifiedEmails"])?;
                for purchase in tx.list("purchase")? {
                    if !purchase["customerId"].is_null()
                        || purchase["state"] != "active"
                        || purchase["buyerEmail"].is_null()
                        || !emails.contains(&purchase["buyerEmail"])
                    {
                        continue;
                    }
                    if purchase["deploymentId"] != tx.deployment() {
                        return Err(Error::ForeignScope);
                    }
                    issue_claim(tx, &purchase, at, &sign)?;
                    audit(tx, &purchase, &subject, "claim.customer_recovery", &now)?;
                }
                Ok(json!({"queued":true}))
            }
            Command::Claim { id: link, token } => {
                let mut row = proof(tx, "claim", &link, &token, at)?;
                if !array(&customer["verifiedEmails"])?.contains(&row["email"]) {
                    return Err(Error::InvalidEmail);
                }
                let purchase_id = string(&row["purchaseId"])?.to_owned();
                let mut purchase = tx
                    .get("purchase", &purchase_id)?
                    .ok_or(Error::InvalidCredentials)?;
                if !same(&purchase, &row)
                    || purchase["id"] != purchase_id
                    || purchase["state"] != "active"
                    || !purchase["customerId"].is_null()
                    || purchase["buyerEmail"] != row["email"]
                {
                    return Err(Error::InvalidCredentials);
                }
                purchase["customerId"] = json!(id);
                purchase["claimedAt"] = json!(now);
                purchase
                    .as_object_mut()
                    .ok_or(Error::InvalidRecord)?
                    .remove("buyerEmail");
                tx.update("purchase", &purchase)?;
                row["consumedAt"] = json!(now);
                tx.update("claim", &row)?;
                for mut grant in tx.list("entitlement")? {
                    if grant["purchaseId"] != purchase_id {
                        continue;
                    }
                    if !same(&grant, &purchase)
                        || (!grant["customerId"].is_null() && grant["customerId"] != id)
                    {
                        return Err(Error::IdentityConflict);
                    }
                    grant["customerId"] = json!(id);
                    tx.update("entitlement", &grant)?;
                }
                queue_roles(tx, &purchase, id, &now)?;
                audit(tx, &purchase, &subject, "purchase.claim", &now)?;
                Ok(json!({"purchaseId":purchase_id}))
            }
        }
    })
}
