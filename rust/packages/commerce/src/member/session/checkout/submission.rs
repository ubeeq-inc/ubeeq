//! Quote or start a checkout. Only the host supplies eligibility and volume membership.
use super::*;
use std::collections::HashSet;
use time::Duration;

pub enum Request {
    Quote,
    Submit { token: String, expected: Option<V> },
}
pub type Failure = (u16, &'static str);
type Reply = std::result::Result<V, Failure>;

fn price(
    tx: &impl Transaction,
    member: &V,
    offer: &V,
    included: &[String],
    now: &str,
) -> Result<V> {
    let base = offer["amountMinor"]
        .as_u64()
        .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991)
        .ok_or(Error::InvalidRecord)?;
    let mut quote =
        json!({"offerVersionId":offer["id"],"currency":offer["currency"],"amountMinor":base});
    if !offer["billing"].is_null() || !offer["external"].is_null() || included.is_empty() {
        return Ok(quote);
    }
    let ids: HashSet<_> = included.iter().map(String::as_str).collect();
    let mut owned = HashSet::new();
    let grants = tx.list("entitlement")?;
    for (kind, state, link) in [
        ("purchase", "active", "purchaseId"),
        ("gift", "claimed", "giftId"),
    ] {
        for row in tx.list(kind)? {
            if row["customerId"] != member["id"]
                || row["state"] != state
                || !same(&row, offer)
                || (kind == "gift" && !row["months"].is_null())
            {
                continue;
            }
            let Some(source) = tx.get("offer", string(&row["offerVersionId"])?)? else {
                continue;
            };
            if !same(&source, offer)
                || !source["billing"].is_null()
                || !source["durationSeconds"].is_null()
            {
                continue;
            }
            let record = string(&row["id"])?;
            for g in &grants {
                if g["customerId"] == member["id"]
                    && same(g, offer)
                    && g[link] == record
                    && g["endsAt"].is_null()
                    && g["benefit"]["type"] == "gallery"
                    && active(g, now)?
                {
                    let id = string(&g["benefit"]["resourceId"])?;
                    if ids.contains(id) {
                        owned.insert(id);
                    }
                }
            }
        }
    }
    if !owned.is_empty() {
        let percent = if owned.len() == 1 { 20u64 } else { 25 };
        let amount = ((base * (100 - percent) + 50) / 100).max(1);
        let mut ids: Vec<_> = owned.into_iter().collect();
        ids.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        quote["amountMinor"] = json!(amount);
        quote["ownershipDiscount"] = json!({"percent":percent,"collectionIds":ids,"baseAmountMinor":base,"discountMinor":base-amount});
    }
    Ok(quote)
}
fn existing(
    tx: &impl Transaction,
    customer: &V,
    version: &str,
    token: &str,
) -> Result<Option<Reply>> {
    let id = key(json!(["checkout", customer["id"], token]));
    let Some(row) = tx.get("checkout", &id)? else {
        return Ok(None);
    };
    if row["deploymentId"] != tx.deployment()
        || row["customerId"] != customer["id"]
        || row["id"] != id
        || row["idempotencyKey"] != token
    {
        return Err(Error::ForeignScope);
    }
    Ok(Some(if row["offerVersionId"] != version {
        Err((409, "idempotency_conflict"))
    } else {
        Ok(json!({"order":row}))
    }))
}

fn connection(tx: &impl Transaction, offer: &V) -> Result<Option<V>> {
    let id = string(&offer["connectionId"])?;
    let Some(app) = tx.checkout_connection(id)? else {
        return Ok(None);
    };
    if app["id"] != id || !same(&app, offer) {
        return Err(Error::ForeignScope);
    }
    if app["acceptsCheckouts"] != true
        || !app["drainingUntil"].is_null()
        || !matches!(app["state"].as_str(), Some("configured" | "verified"))
        || (!offer["merchantId"].is_null() && offer["merchantId"] != app["merchantId"])
    {
        return Ok(None);
    }
    Ok(Some(app))
}

/// The policy callback runs outside storage transactions. The final write
/// rechecks identity, offer publication, connection and price on one snapshot.
pub fn execute(
    repo: &mut impl Repository,
    config: &Config<'_>,
    actor: &Actor<'_>,
    version: &str,
    request: Request,
    policy: impl FnOnce(&V) -> Result<Vec<String>>,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Reply> {
    use Request::*;
    if let Submit { token, .. } = &request {
        if !(8..=200).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Ok(Err((400, "invalid_idempotency_key")));
        }
    }
    let (subject, prior) = repo.transaction(|tx| {
        let at = clock();
        let subject = actor.subject(tx, config, at)?;
        let prior = match &request {
            Submit { token, .. } => existing(
                tx,
                &actor.customer(tx, config, at, Some(&subject))?,
                version,
                token,
            )?,
            Quote => None,
        };
        Ok((subject, prior))
    })?;
    if let Some(row) = prior {
        return Ok(row);
    }
    let Some(offer) = repo
        .transaction(|tx| {
            let offer = tx.get("offer", version)?;
            if offer
                .as_ref()
                .is_some_and(|o| o["deploymentId"] != tx.deployment())
            {
                return Err(Error::ForeignScope);
            }
            Ok(offer)
        })?
        .filter(|o| o["published"] == true)
    else {
        return Ok(Err((404, "offer_not_found")));
    };
    if offer["id"] != version
        || string(&offer["ownerId"]).is_err()
        || !matches!(offer["environment"].as_str(), Some("sandbox" | "live"))
        || string(&offer["currency"]).is_err()
    {
        return Err(Error::ForeignScope);
    }
    let included = policy(&offer)?;
    let unavailable = (409, "payment_connection_unavailable");
    if let Submit { expected, .. } = &request {
        if repo.transaction(|tx| connection(tx, &offer))?.is_none() {
            return Ok(Err(unavailable));
        }
        for attempt in 0..8 {
            match credentials::scoped_limit(
                repo,
                "checkout",
                &subject,
                30,
                Duration::hours(1),
                &clock,
            ) {
                Err(Error::StaleRevision) if attempt < 7 => continue,
                result => {
                    result?;
                    break;
                }
            }
        }
        if expected.as_ref().is_some_and(|v| {
            !v.as_u64()
                .is_some_and(|n| n > 0 && n <= 9_007_199_254_740_991)
        }) {
            return Ok(Err((400, "invalid_expected_price")));
        }
    }
    for _ in 0..8 {
        let mut changed = false;
        let result = repo.transaction(|tx| {
            let at=clock();
            let now=stamp(at)?;
            let member=actor.customer(tx,config,at,Some(&subject))?;
            if let Submit{token,..}=&request{
                if let Some(row)=existing(tx,&member,version,token)?{return Ok(row)}
                if array(&member["verifiedEmails"])?.is_empty(){return Ok(Err((403,"verified_recovery_email_required")))}
            }
            if offer["deploymentId"]!=tx.deployment(){return Err(Error::ForeignScope)}
            if tx.get("offer",version)?.as_ref()!=Some(&offer){return Ok(Err((409,"offer_unavailable")))}
            let app=if matches!(request,Submit{..}){
                let Some(app)=connection(tx,&offer)? else{return Ok(Err(unavailable))};
                Some(app)
            }else{None};
            crate::claim_pending(tx,&member,at,&now)?;
            let quote=price(tx,&member,&offer,&included,&now)?;
            let Submit{token,expected}=&request else{return Ok(Ok(quote))};
            if expected.as_ref().is_some_and(|n|*n!=quote["amountMinor"]){
                // Roll back even newly claimed gifts on a stale quote.
                changed=true;
                return Err(Error::StaleRevision)
            }
            let customer=string(&member["id"])?;
            let id=key(json!(["checkout",customer,token]));
            let reference=Uuid::new_v4().to_string();
            let mut order = extend(base(&offer, &id, &now), json!({
                "customerId":customer,"offerVersionId":version,
                "connectionId":offer["connectionId"],"currency":offer["currency"],"amountMinor":quote["amountMinor"],
                "reference":reference,"idempotencyKey":token,"captureRequestId":Uuid::new_v4().to_string(),"state":"creating"
            }));
            let app=app.ok_or(Error::InvalidRecord)?;
            for (k,row) in [("merchantId",&app),("billing",&offer),("ownershipDiscount",&quote)]{
                if !row[k].is_null(){order[k]=row[k].clone();}
            }
            tx.insert_checkout(&order,&key(json!(["checkout-idempotency",customer,token])),&key(json!(["order-reference",reference])))?;
            if !crate::creation::enqueue(tx,&order,&now)?{return Err(Error::InvalidRecord)}
            Ok(Ok(json!({"order":order})))
        });
        if changed {
            return Ok(Err((409, "checkout_price_changed")));
        }
        if result != Err(Error::StaleRevision) {
            return result;
        }
    }
    Err(Error::StaleRevision)
}
