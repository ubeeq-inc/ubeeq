//! Settle independently verified capture evidence for checkouts and mapped external purchases.
//! The caller owns the transaction and must roll back on every error.
use super::*;
use time::{Duration, format_description::well_known::Rfc3339};

pub struct ResultSet {
    pub payments: Vec<V>,
    /// Only mark the scoped provider connection verified after commit.
    pub verified: bool,
}

fn amount(value: &V) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(Error::InvalidRecord)
}
fn instant(value: &V) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(string(value)?, &Rfc3339).map_err(|_| Error::InvalidRecord)
}
fn optional(row: &mut V, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        row[name] = json!(value);
    } else if let Some(fields) = row.as_object_mut() {
        fields.remove(name);
    }
}
fn put(tx: &impl Transaction, kind: &str, row: &V, exists: bool) -> Result<()> {
    if exists {
        tx.update(kind, row)
    } else {
        tx.insert(kind, row, None)
    }
}

fn refunds(tx: &impl Transaction, order: &V, id: &str, e: &V, now: &str) -> Result<u64> {
    if !e["refunds"].is_null() {
        for refund in array(&e["refunds"])? {
            let rid = string(&refund["id"])?;
            let key = key(json!(["refund", id, rid]));
            let prior = tx.get("refund", &key)?;
            let value = amount(&refund["amountMinor"])?;
            let state = string(&refund["state"])?;
            if let Some(old) = &prior {
                if !same(old, order) || old["paymentId"] != id || old["providerRefundId"] != rid {
                    return Err(Error::ForeignScope);
                }
                if old["state"] == "COMPLETED" {
                    continue;
                }
            }
            let row = extend(
                base(order, &key, now),
                json!({"paymentId":id,"providerRefundId":rid,"amountMinor":value,"state":state}),
            );
            put(tx, "refund", &row, prior.is_some())?;
        }
    }
    let mut total = 0u64;
    for r in tx
        .list("refund")?
        .iter()
        .filter(|r| r["paymentId"] == id && r["state"] == "COMPLETED")
    {
        if !same(r, order) {
            return Err(Error::ForeignScope);
        }
        total = total
            .checked_add(amount(&r["amountMinor"])?)
            .ok_or(Error::InvalidRecord)?;
    }
    Ok(total.max(amount(&e["refundedMinor"])?))
}

type Signer<'a> = &'a dyn Fn(&[u8]) -> String;
struct External<'a> {
    sign: Signer<'a>,
    review: Option<&'static str>,
}

fn grant(
    tx: &impl Transaction,
    order: &V,
    offer: &V,
    e: &V,
    payment: &str,
    at: OffsetDateTime,
    signer: Option<Signer<'_>>,
) -> Result<()> {
    let now = stamp(at)?;
    let id = key(json!(["purchase", payment]));
    let customer = if signer.is_some() {
        None
    } else {
        Some(string(&order["customerId"])?)
    };
    let content = gift::contents(tx, offer)?;
    let mut purchase = extend(
        base(order, &id, &now),
        json!({
            "paymentId":payment,"offerVersionId":offer["id"],"state":"active"
        }),
    );
    if let Some(id) = customer {
        purchase["customerId"] = json!(id);
        purchase["claimedAt"] = json!(now);
    }
    if !offer["billing"].is_null() || !content["collectionRoots"].is_null() {
        purchase["contentOfferVersionId"] = content["id"].clone();
    }
    if let Some(email) = e["buyerEmail"].as_str().filter(|s| !s.is_empty()) {
        validate_email(email)?;
        purchase["buyerEmail"] = json!(email.to_lowercase());
    }
    tx.insert(
        "purchase",
        &purchase,
        Some(&key(json!(["purchase-payment", payment]))),
    )?;
    let end = match offer["billing"].as_str() {
        Some("month") => Some(gift::period_end(instant(&e["paidAt"])?, 1)?),
        Some("year") => Some(gift::period_end(instant(&e["paidAt"])?, 12)?),
        Some(_) => return Err(Error::InvalidRecord),
        None if !offer["durationSeconds"].is_null() && offer["durationSeconds"] != 0 => {
            let seconds = amount(&offer["durationSeconds"])?;
            Some(stamp(
                at.checked_add(Duration::seconds(seconds as i64))
                    .ok_or(Error::InvalidRecord)?,
            )?)
        }
        None => None,
    };
    for benefit in gift::benefits(offer, &content)? {
        let assets = gift::asset_ids(tx, &content, &benefit, &now)?;
        let gid = key(json!(["grant", id, benefit]));
        let mut row = extend(
            base(order, &gid, &now),
            json!({
                "purchaseId":id,"source":"payment","benefit":benefit,
                "assetIds":assets,"startsAt":now,"state":"active"
            }),
        );
        optional(&mut row, "customerId", customer);
        optional(&mut row, "endsAt", end.as_deref());
        tx.insert("entitlement", &row, None)?;
    }
    if let Some(sign) = signer {
        return member::session::recovery::issue_claim(tx, &purchase, at, sign);
    }
    delivery::queue_roles(tx, order, customer.ok_or(Error::InvalidRecord)?, &now)
}

fn access(
    tx: &impl Transaction,
    order: &V,
    offer: &V,
    payment: &V,
    e: &V,
    at: OffsetDateTime,
    signer: Option<Signer<'_>>,
) -> Result<()> {
    let pid = string(&payment["id"])?;
    let id = key(json!(["purchase", pid]));
    let existing = tx.get("purchase", &id)?;
    if existing.as_ref().is_some_and(|p| {
        !same(p, order)
            || p["paymentId"] != pid
            || (signer.is_none() && p["customerId"] != order["customerId"])
            || p["offerVersionId"] != payment["offerVersionId"]
    }) {
        return Err(Error::ForeignScope);
    }
    match payment["state"].as_str() {
        Some("completed" | "partially_refunded") if existing.is_none() => {
            grant(tx, order, offer, e, pid, at, signer)
        }
        Some("refunded" | "reversed") => {
            let customer = existing
                .as_ref()
                .and_then(|p| p["customerId"].as_str())
                .map(str::to_owned);
            if let Some(mut purchase) = existing {
                purchase["state"] = json!("revoked");
                tx.update("purchase", &purchase)?;
            }
            for mut row in tx
                .list("entitlement")?
                .into_iter()
                .filter(|g| g["purchaseId"] == id)
            {
                if !same(&row, order) || row["customerId"].as_str() != customer.as_deref() {
                    return Err(Error::ForeignScope);
                }
                row["state"] = json!("revoked");
                tx.update("entitlement", &row)?;
            }
            if let Some(customer) = customer {
                delivery::queue_roles(tx, order, &customer, &stamp(at)?)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn apply(
    tx: &impl Transaction,
    order: &mut V,
    offer: &V,
    e: &V,
    event: Option<&str>,
    at: OffsetDateTime,
    external: Option<External<'_>>,
) -> Result<(V, bool)> {
    let now = stamp(at)?;
    let capture = string(&e["captureId"])?;
    let merchant = string(&e["merchantId"])?;
    let paid = amount(&e["paidMinor"])?;
    let currency = string(&e["currency"])?;
    let updated = instant(&e["updatedAt"])?;
    let status = string(&e["status"])?;
    if e["orderId"] != order["providerOrderId"]
        || merchant != order["merchantId"]
        || paid == 0
        || !matches!(
            currency,
            "JPY"
                | "HUF"
                | "TWD"
                | "AUD"
                | "BRL"
                | "CAD"
                | "CHF"
                | "CNY"
                | "CZK"
                | "DKK"
                | "EUR"
                | "GBP"
                | "HKD"
                | "ILS"
                | "MXN"
                | "MYR"
                | "NOK"
                | "NZD"
                | "PHP"
                | "PLN"
                | "SEK"
                | "SGD"
                | "THB"
                | "USD"
        )
        || !matches!(
            status,
            "pending" | "completed" | "failed" | "partially_refunded" | "refunded" | "reversed"
        )
    {
        return Err(Error::InvalidRecord);
    }
    let id = key(json!([
        "payment",
        tx.deployment(),
        order["ownerId"],
        order["environment"],
        merchant,
        capture
    ]));
    let prior = tx.get("payment", &id)?;
    if prior.as_ref().is_some_and(|p| {
        !same(p, order)
            || p["connectionId"] != order["connectionId"]
            || p["checkoutId"] != order["id"]
            || p["providerOrderId"] != order["providerOrderId"]
            || p["providerPaymentId"] != capture
            || p["merchantId"] != merchant
            || (!p["offerVersionId"].is_null() && p["offerVersionId"] != offer["id"])
    }) {
        return Err(Error::ForeignScope);
    }
    let mut invalid = (e["unsupported"] == true).then_some("unsupported_payment_configuration");
    if let Some(source) = &external {
        invalid = source.review.or(invalid);
    } else if matches!(status, "completed" | "partially_refunded") {
        let customer = string(&order["customerId"])?;
        let member = tx.get("customer", customer)?.ok_or(Error::InvalidRecord)?;
        if member["deploymentId"] != tx.deployment()
            || member["id"] != customer
            || member["ownerId"] != customer
            || member["environment"] != "live"
        {
            return Err(Error::ForeignScope);
        }
        if !member["erasedAt"].is_null() {
            invalid = Some("customer_erased");
        }
    }
    if external.is_none() && order["reference"] != e["reference"] {
        invalid = Some("order_or_merchant_mismatch");
    }
    if !offer["billing"].is_null() {
        if offer["billing"] != order["billing"]
            || e["subscriptionInterval"] != order["billing"]
            || order["providerPlanId"].is_null()
            || e["subscriptionPlanId"] != order["providerPlanId"]
        {
            invalid = Some("subscription_plan_mismatch");
        }
        if !instant(&e["paidAt"]).is_ok_and(|t| t.unix_timestamp() <= at.unix_timestamp() + 300) {
            invalid = Some("subscription_payment_period_missing");
        }
    }
    let price = if external.is_some() { offer } else { &*order };
    if !offer.is_null() && (price["currency"] != currency || price["amountMinor"] != paid) {
        invalid = Some("amount_or_currency_mismatch");
    }
    if external.is_some() && !e["buyerEmail"].as_str().is_some_and(|s| !s.is_empty()) {
        invalid = Some("verified_buyer_email_required");
    }
    if prior
        .as_ref()
        .is_some_and(|p| p["paidMinor"] != paid || p["currency"] != currency)
    {
        invalid = Some("payment_identity_mismatch");
    }
    let exists = prior.is_some();
    let mut payment=prior.unwrap_or_else(||extend(base(order,&id,&now),json!({
        "connectionId":order["connectionId"],"merchantId":merchant,"providerPaymentId":capture,
        "providerOrderId":e["orderId"],
        "currency":currency,"paidMinor":paid,"refundedMinor":0,"state":"pending","providerUpdatedAt":e["updatedAt"]
    })));
    if !exists || invalid.is_none() {
        optional(&mut payment, "checkoutId", order["id"].as_str());
        optional(&mut payment, "offerVersionId", offer["id"].as_str());
    }
    let previous = instant(&payment["providerUpdatedAt"])?;
    let original = amount(&payment["paidMinor"])?;
    let refunded = refunds(tx, order, &id, e, &now)?
        .max(amount(&payment["refundedMinor"])?)
        .max(if status == "refunded" { original } else { 0 });
    if refunded > original {
        invalid = Some("refund_total_exceeds_payment");
    }
    let old = string(&payment["state"])?;
    let state = if invalid.is_some() {
        if matches!(old, "reversed" | "refunded") {
            old
        } else {
            "needs_review"
        }
    } else if status == "reversed" || old == "reversed" {
        "reversed"
    } else if refunded >= original || old == "refunded" {
        "refunded"
    } else if refunded > 0 || status == "partially_refunded" {
        "partially_refunded"
    } else if updated >= previous {
        status
    } else {
        old
    }
    .to_owned();
    let reason = invalid.or_else(|| {
        (state == "partially_refunded").then_some("partial_refund_access_remains_active")
    });
    payment["state"] = json!(state);
    payment["refundedMinor"] = json!(refunded);
    payment["updatedAt"] = json!(now);
    payment["providerUpdatedAt"] = json!(stamp(previous.max(updated))?);
    optional(&mut payment, "reviewReason", reason);
    if let Some(dispute) = e["dispute"].as_str() {
        payment["dispute"] = json!(dispute);
    }
    if let Some(event) = event {
        payment["notificationEventId"] = json!(event);
    }
    put(tx, "payment", &payment, exists)?;
    let settled = matches!(
        state.as_str(),
        "completed" | "partially_refunded" | "refunded" | "reversed"
    );
    if external.is_none() {
        order["state"] = json!(if invalid.is_some() {
            "needs_review"
        } else if settled {
            "completed"
        } else if state == "failed" {
            "failed"
        } else {
            "pending"
        });
        optional(order, "reviewReason", invalid);
        tx.update("checkout", order)?;
    }
    access(tx, order, offer, &payment, e, at, external.map(|x| x.sign))?;
    let mut audit = extend(
        base(order, &Uuid::new_v4().to_string(), &now),
        json!({"actorId":"provider","action":"payment.reconcile","resourceId":id}),
    );
    optional(&mut audit, "reason", reason);
    tx.insert("audit", &audit, None)?;
    Ok((payment, invalid.is_none() && settled))
}

/// Accept only independent provider reads for this exact stored checkout.
/// A supplied notification must be verified in the same connection scope.
pub fn reconcile(
    tx: &impl Transaction,
    checkout: &V,
    evidence: &[V],
    event: Option<&str>,
    at: OffsetDateTime,
) -> Result<ResultSet> {
    let id = string(&checkout["id"])?;
    if checkout["deploymentId"] != tx.deployment()
        || !matches!(checkout["environment"].as_str(), Some("sandbox" | "live"))
    {
        return Err(Error::ForeignScope);
    }
    if tx.get("checkout", id)?.as_ref() != Some(checkout) {
        return Err(Error::StaleRevision);
    }
    for field in [
        "customerId",
        "ownerId",
        "reference",
        "connectionId",
        "merchantId",
        "providerOrderId",
    ] {
        string(&checkout[field])?;
    }
    let version = string(&checkout["offerVersionId"])?;
    let offer = tx.get("offer", version)?.ok_or(Error::InvalidRecord)?;
    if !same(&offer, checkout)
        || offer["id"] != version
        || offer["connectionId"] != checkout["connectionId"]
        || (!offer["merchantId"].is_null() && offer["merchantId"] != checkout["merchantId"])
        || offer["billing"] != checkout["billing"]
    {
        return Err(Error::ForeignScope);
    }
    if let Some(event) = event {
        let row = tx.get("event", event)?.ok_or(Error::InvalidRecord)?;
        if !same(&row, checkout)
            || row["connectionId"] != checkout["connectionId"]
            || row["verification"] != "verified"
        {
            return Err(Error::ForeignScope);
        }
    }
    let mut order = checkout.clone();
    let mut result = ResultSet {
        payments: vec![],
        verified: false,
    };
    for e in evidence {
        let (payment, verified) = apply(tx, &mut order, &offer, e, event, at, None)?;
        result.payments.push(payment);
        result.verified |= verified;
    }
    Ok(result)
}

/// Capture worker binding for stores supporting atomic merchant verification.
/// Split one-time payments are always reviewed even when a provider omits
/// the unsupported flag. Never infer success from an empty observation.
pub fn settle_capture(
    tx: &impl Transaction,
    order: &V,
    rows: &[V],
    at: OffsetDateTime,
) -> Result<()> {
    if rows.is_empty() || !order["billing"].is_null() {
        return Err(Error::InvalidRecord);
    }
    let mut evidence = rows.to_vec();
    let conflicting = tx.list("payment")?.iter().any(|p| {
        p["checkoutId"] == order["id"] && p["providerPaymentId"] != evidence[0]["captureId"]
    });
    if evidence.len() > 1 || conflicting {
        for row in &mut evidence {
            row.as_object_mut()
                .ok_or(Error::InvalidRecord)?
                .insert("unsupported".into(), json!(true));
        }
    }
    let result = reconcile(tx, order, &evidence, None, at)?;
    if result.verified {
        tx.record_verified_payment(&result.payments[0])?;
    }
    Ok(())
}

/// Size of the portable, uncompressed ZIP including local and central
/// headers. JS replaces each non-ASCII UTF-16 code unit with one underscore.
pub fn package_size(tx: &impl Transaction, offer: &V) -> Result<u64> {
    let files = array(&offer["files"])?;
    if files.len() > 65535 {
        return Err(Error::InvalidAsset);
    }
    let mut total = 22u64;
    for file in files {
        let id = string(file)?;
        let asset = tx.get("asset", id)?.ok_or(Error::InvalidAsset)?;
        if !same(&asset, offer) || asset["id"] != id || asset["deploymentId"] != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        let label = asset["label"].as_str().ok_or(Error::InvalidAsset)?;
        let name = id.len() + 1 + label.encode_utf16().take(100).count();
        if name > 65535 {
            return Err(Error::InvalidAsset);
        }
        total += amount(&asset["byteLength"])? + 76 + 2 * name as u64;
        if total > u32::MAX as u64 {
            return Err(Error::InvalidAsset);
        }
    }
    Ok(total)
}

/// Only the leased webhook worker can select an external settlement.
pub(crate) fn external(
    tx: &impl Transaction,
    event: &V,
    e: &V,
    at: OffsetDateTime,
    sign: Signer<'_>,
) -> Result<(V, bool)> {
    let deployment = tx.deployment();
    let owner = string(&event["ownerId"])?;
    let environment = string(&event["environment"])?;
    let connection = string(&event["connectionId"])?;
    let merchant = string(&e["merchantId"])?;
    let capture = string(&e["captureId"])?;
    let provider = string(&e["orderId"])?;
    let event_id = string(&event["id"])?;
    if event["deploymentId"] != deployment
        || event["verification"] != "verified"
        || tx.get("event", event_id)?.as_ref() != Some(event)
        || tx
            .list("checkout")?
            .iter()
            .any(|o| same(o, event) && o["providerOrderId"] == provider)
    {
        return Err(Error::ForeignScope);
    }
    let mut scope = json!({"deploymentId":deployment,"ownerId":owner,"environment":environment,"connectionId":connection,"merchantId":merchant,"providerOrderId":provider});
    let payment = key(json!([
        "payment",
        deployment,
        owner,
        environment,
        merchant,
        capture
    ]));
    let prior = tx.get("payment", &payment)?;
    let mut reason = "unknown_offer_mapping";
    let mut version = prior
        .as_ref()
        .and_then(|p| p["offerVersionId"].as_str())
        .map(str::to_owned);
    if version.is_none() {
        if let Some(sku) = e["mappingId"].as_str().filter(|s| !s.is_empty()) {
            let id = key(json!([
                "external-mapping",
                deployment,
                owner,
                environment,
                merchant,
                sku
            ]));
            if let Some(mapping) = tx.get("externalMapping", &id)? {
                if !same(&mapping, event)
                    || mapping["id"] != id
                    || mapping["merchantId"] != merchant
                    || mapping["mappingId"] != sku
                {
                    return Err(Error::ForeignScope);
                }
                version = Some(string(&mapping["offerVersionId"])?.to_owned());
            } else {
                let mut candidates = tx.list("offer")?.into_iter().filter(|o| {
                    same(o, event)
                        && o["merchantId"] == merchant
                        && o["external"]["mappingId"] == sku
                        && string(&o["external"]["validatedAt"]).is_ok()
                });
                if let Some(candidate) = candidates.next() {
                    if candidates.next().is_some() {
                        reason = "ambiguous_offer_mapping";
                    } else {
                        version = Some(string(&candidate["id"])?.to_owned());
                    }
                }
            }
        }
    }
    let offer = if let Some(version) = version {
        let offer = tx.get("offer", &version)?.ok_or(Error::InvalidRecord)?;
        if !same(&offer, event)
            || offer["id"] != version
            || offer["merchantId"] != merchant
            || offer["connectionId"] != connection
        {
            return Err(Error::ForeignScope);
        }
        offer
    } else {
        V::Null
    };
    apply(
        tx,
        &mut scope,
        &offer,
        e,
        Some(event_id),
        at,
        Some(External {
            sign,
            review: offer.is_null().then_some(reason),
        }),
    )
}
