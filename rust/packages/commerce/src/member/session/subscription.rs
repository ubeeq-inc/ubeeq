//! Member-initiated subscription cancellation. Provider I/O is outside
//! repository transactions. An uncertain POST may only be reconciled by read.
use super::{recovery::Actor, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Observe,
    Cancel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Active,
    Terminal,
    Rejected,
    Unknown,
    Unavailable,
    Mismatch,
}
pub type Reply = std::result::Result<V, (u16, &'static str)>;
const UNKNOWN: (u16, &str) = (503, "provider_outcome_unknown");
const MISSING: (u16, &str) = (404, "checkout_not_found");

fn binding(order: &V) -> V {
    json!([
        order["deploymentId"],
        order["ownerId"],
        order["environment"],
        order["id"],
        order["customerId"],
        order["connectionId"],
        order["providerOrderId"],
        order["providerPlanId"],
        order["reference"],
        order["merchantId"],
        order["billing"]
    ])
}

fn audit(
    tx: &impl Transaction,
    order: &V,
    subject: &str,
    action: &str,
    id: &str,
    at: OffsetDateTime,
) -> Result<()> {
    tx.insert(
        "audit",
        &extend(
            base(order, id, &stamp(at)?),
            json!({"actorId":subject,"action":action,"resourceId":order["id"]}),
        ),
        None,
    )
}

/// The provider must validate the remote subscription identity before
/// returning Active or Terminal. Rejected means a definitive failed POST.
/// A lost response or ambiguous status must return Unknown.
pub fn cancel(
    repo: &mut impl Repository,
    config: &Config<'_>,
    actor: &Actor<'_>,
    id: &str,
    clock: impl Fn() -> OffsetDateTime,
    mut provider: impl FnMut(&V, Action) -> Outcome,
) -> Result<Reply> {
    let Some((order, subject)) = repo.transaction(|tx| {
        let at = clock();
        let subject = actor.subject(tx, config, at)?;
        let customer = actor.customer(tx, config, at, Some(&subject))?;
        let Some(order) = tx.get("checkout", id)? else {
            return Ok(None);
        };
        if order["customerId"] != string(&customer["id"])? {
            return Ok(None);
        }
        if order["deploymentId"] != tx.deployment()
            || order["id"] != id
            || string(&order["ownerId"]).is_err()
            || !matches!(order["environment"].as_str(), Some("live" | "sandbox"))
        {
            return Err(Error::ForeignScope);
        }
        Ok(Some((order, subject)))
    })?
    else {
        return Ok(Err(MISSING));
    };
    if !matches!(order["billing"].as_str(), Some("month" | "year"))
        || [
            "connectionId",
            "providerOrderId",
            "reference",
            "providerPlanId",
        ]
        .iter()
        .any(|k| string(&order[*k]).is_err())
    {
        return Ok(Err((409, "subscription_unavailable")));
    }
    let success = || Ok(json!({"cancelled":true}));
    let identity = binding(&order);
    let done = key(json!(["subscription.cancel", identity]));
    let remote = provider(&order, Action::Observe);
    let mut rejected = None;
    match remote {
        Outcome::Terminal => {}
        Outcome::Active => {
            let permit = repo.transaction(|tx| {
                let at = clock();
                let member = actor.customer(tx, config, at, Some(&subject))?;
                let current = tx.get("checkout", id)?.ok_or(Error::StaleRevision)?;
                if binding(&current) != identity || member["id"] != order["customerId"] {
                    return Err(Error::StaleRevision);
                }
                if tx.get("audit", &done)?.is_some() || current["subscriptionState"] == "CANCELLED"
                {
                    return Ok(None);
                }
                let mut request = key(json!(["subscription.cancel.request", identity]));
                // Only a documented provider rejection permits another POST.
                loop {
                    let refused = key(json!(["subscription.cancel.rejected", request]));
                    if tx.get("audit", &request)?.is_none() {
                        audit(
                            tx,
                            &current,
                            &subject,
                            "subscription.cancel.request",
                            &request,
                            at,
                        )?;
                        return Ok(Some(refused));
                    }
                    let Some(record) = tx.get("audit", &refused)? else {
                        return Ok(None);
                    };
                    if !same(&record, &current)
                        || record["resourceId"] != id
                        || record["action"] != "subscription.cancel.rejected"
                    {
                        return Err(Error::ForeignScope);
                    }
                    request = key(json!(["subscription.cancel.request", refused]));
                }
            })?;
            let Some(refused) = permit else {
                return Ok(Err(UNKNOWN));
            };
            match provider(&order, Action::Cancel) {
                Outcome::Terminal => {}
                Outcome::Rejected => rejected = Some(refused),
                _ => return Ok(Err(UNKNOWN)),
            }
        }
        Outcome::Mismatch => return Ok(Err((400, "subscription_identity_mismatch"))),
        Outcome::Unavailable => return Ok(Err((503, "payment_credentials_unavailable"))),
        _ => return Ok(Err(UNKNOWN)),
    }
    // Preserve confirmed evidence even when the session expired during I/O.
    repo.transaction(|tx| {
        let mut current = tx.get("checkout", id)?.ok_or(Error::StaleRevision)?;
        if binding(&current) != identity {
            return Err(Error::StaleRevision);
        }
        if let Some(refused) = rejected {
            audit(
                tx,
                &current,
                &subject,
                "subscription.cancel.rejected",
                &refused,
                clock(),
            )?;
            return Ok(Err((400, "provider_rejected")));
        }
        if tx.get("audit", &done)?.is_none() {
            audit(
                tx,
                &current,
                &subject,
                "subscription.cancel",
                &done,
                clock(),
            )?;
        }
        current["subscriptionState"] = json!("CANCELLED");
        tx.update("checkout", &current)?;
        Ok(success())
    })
}
