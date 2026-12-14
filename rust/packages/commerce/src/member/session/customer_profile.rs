//! Customer profile operations for an authenticated, tenant-bound host.
use super::recovery::Actor;
use super::*;
use crate::delivery::queue_roles;
use std::collections::{BTreeMap, HashSet};
use time::Duration;

/// Only ephemeral customer records may be deleted. Remove any matching
/// secondary keys in the same transaction. Keep financial and audit records.
#[derive(Clone, Copy)]
pub enum Ephemeral {
    DiscordRole,
    DiscordSetup,
    Claim,
    EmailProof,
    OAuth,
    Session,
    Login,
}
impl Ephemeral {
    pub fn kind(self) -> &'static str {
        match self {
            Self::DiscordRole => "discordRole",
            Self::DiscordSetup => "discordSetup",
            Self::Claim => "claim",
            Self::EmailProof => "emailProof",
            Self::OAuth => "oauth",
            Self::Session => "session",
            Self::Login => "login",
        }
    }
}
pub trait Erasure: Transaction {
    fn remove_ephemeral(&self, kind: Ephemeral, id: &str) -> Result<()>;
}
pub enum Operation {
    Read,
    RetryDiscord,
    Erase,
}
#[derive(Debug, PartialEq)]
pub enum Response {
    Body(V),
    CancelSubscriptions,
}

/// Apply the shared HTTP budget before dispatch, using the gateway source
/// address. Never use caller-controlled forwarding headers.
pub fn http_limit(
    repo: &mut impl Repository,
    source: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<()> {
    credentials::rate_limit(
        repo,
        "commerce_http",
        source,
        300,
        Duration::minutes(1),
        &clock,
    )
}

/// Use the independent webhook bucket for provider callbacks.
pub fn webhook_limit(
    repo: &mut impl Repository,
    source: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<()> {
    credentials::rate_limit(
        repo,
        "webhook_http",
        source,
        300,
        Duration::minutes(1),
        &clock,
    )
}

fn scopes(tx: &impl Transaction, id: &str, revoke: bool) -> Result<Vec<V>> {
    let mut scopes = BTreeMap::new();
    for mut row in tx.list("entitlement")? {
        if row["customerId"] != id {
            continue;
        }
        if row["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if revoke {
            row["state"] = json!("revoked");
            tx.update("entitlement", &row)?;
        }
        let key = (
            string(&row["ownerId"])?.to_owned(),
            string(&row["environment"])?.to_owned(),
        );
        scopes.insert(key, row);
    }
    Ok(scopes.into_values().collect())
}

fn erase(tx: &impl Erasure, mut customer: V, now: &str) -> Result<Response> {
    let id = string(&customer["id"])?.to_owned();
    if tx.list("checkout")?.iter().any(|order| {
        order["customerId"] == id
            && !order["billing"].is_null()
            && order["state"] != "failed"
            && !matches!(
                order["subscriptionState"].as_str(),
                Some("CANCELLED" | "EXPIRED")
            )
    }) {
        return Ok(Response::CancelSubscriptions);
    }
    let subject = string(&customer["subjectId"])?.to_owned();
    customer["erasedAt"] = json!(now);
    customer["subjectId"] = json!("erased");
    customer["verifiedEmails"] = json!([]);
    customer
        .as_object_mut()
        .ok_or(Error::InvalidRecord)?
        .remove("discordUserId");
    tx.update("customer", &customer)?;
    let scopes = scopes(tx, &id, true)?;
    let mut purchases = HashSet::new();
    for mut purchase in tx.list("purchase")? {
        if purchase["customerId"] != id {
            continue;
        }
        purchases.insert(string(&purchase["id"])?.to_owned());
        purchase
            .as_object_mut()
            .ok_or(Error::InvalidRecord)?
            .remove("buyerEmail");
        tx.update("purchase", &purchase)?;
    }
    for mut gift in tx.list("gift")? {
        if gift["customerId"] == id {
            gift["recipientEmail"] = json!("erased");
            tx.update("gift", &gift)?;
        }
    }
    for kind in [
        Ephemeral::Claim,
        Ephemeral::EmailProof,
        Ephemeral::OAuth,
        Ephemeral::Session,
        Ephemeral::Login,
    ] {
        for row in tx.list(kind.kind())? {
            let remove = match kind {
                Ephemeral::Claim => row["purchaseId"]
                    .as_str()
                    .is_some_and(|p| purchases.contains(p)),
                Ephemeral::Login => row["subjectId"] == subject,
                _ => row["customerId"] == id,
            };
            if remove {
                tx.remove_ephemeral(kind, string(&row["id"])?)?;
            }
        }
    }
    for scope in scopes {
        queue_roles(tx, &scope, &id, now)?;
        let audit = extend(
            base(&scope, &Uuid::new_v4().to_string(), now),
            json!({
                "actorId":"customer","action":"customer.erase","resourceId":id,
                "reason":"Financial records retained under configured policy"
            }),
        );
        tx.insert("audit", &audit, None)?;
    }
    Ok(Response::Body(json!({"erased":true})))
}

pub fn execute<R: Repository>(
    repo: &mut R,
    config: &Config<'_>,
    actor: Actor<'_>,
    operation: Operation,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Response>
where
    for<'a> R::Tx<'a>: Erasure,
{
    let subject = if matches!(operation, Operation::RetryDiscord) {
        let subject = repo.transaction(|tx| actor.subject(tx, config, clock()))?;
        credentials::scoped_limit(
            repo,
            "customer_discord_retry",
            &subject,
            10,
            Duration::hours(1),
            &clock,
        )?;
        Some(subject)
    } else {
        None
    };
    repo.transaction(|tx| {
        let at = clock();
        let customer = actor.customer(tx, config, at, subject.as_deref())?;
        match operation {
            Operation::Read => Ok(Response::Body(customer)),
            Operation::RetryDiscord => {
                let id = string(&customer["id"])?;
                let now = stamp(at)?;
                for scope in scopes(tx, id, false)? {
                    queue_roles(tx, &scope, id, &now)?;
                }
                Ok(Response::Body(json!({"queued":true})))
            }
            Operation::Erase => erase(tx, customer, &stamp(at)?),
        }
    })
}
