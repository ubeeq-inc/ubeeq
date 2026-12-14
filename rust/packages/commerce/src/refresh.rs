//! Refresh a member's collection offers outside the gift claim transaction.
//! A host holds its storage lock across latest, preparation and apply.
use super::*;

/// A trusted row read inside the scoped Commerce transaction.
pub struct Offer(pub(crate) V);
impl Offer {
    pub fn row(&self) -> &V {
        &self.0
    }
}

/// Discover purchases, claimed gifts and pending gifts to a verified email.
pub fn candidates(tx: &impl Transaction, subject: &str, at: OffsetDateTime) -> Result<Vec<Offer>> {
    let member = customer(tx, subject, &stamp(at)?)?;
    let emails = array(&member["verifiedEmails"])?;
    // A logical offer ID can repeat in another owner or environment.
    // Keep the first position and the last matching version in each scope.
    let mut offers: Vec<Offer> = vec![];
    for kind in ["purchase", "gift"] {
        for row in tx.list(kind)? {
            let mine = row["customerId"] == member["id"];
            let include = if kind == "purchase" {
                mine && row["state"] == "active"
            } else {
                row["state"] != "revoked"
                    && (mine
                        || (row["state"] == "pending" && emails.contains(&row["recipientEmail"])))
            };
            if !include {
                continue;
            }
            let Some(offer) = tx.get("offer", string(&row["offerVersionId"])?)? else {
                continue;
            };
            if !same(&offer, &row) || offer["deploymentId"] != tx.deployment() {
                return Err(Error::ForeignScope);
            }
            string(&offer["offerId"])?;
            if let Some(existing) = offers
                .iter_mut()
                .find(|v| same(&v.0, &offer) && v.0["offerId"] == offer["offerId"])
            {
                existing.0 = offer;
            } else {
                offers.push(Offer(offer))
            }
        }
    }
    Ok(offers)
}

pub fn latest(tx: &impl Transaction, scope: &Offer) -> Result<Option<Offer>> {
    if scope.0["deploymentId"] != tx.deployment() {
        return Err(Error::ForeignScope);
    }
    let mut best = None;
    let mut version = None;
    for row in tx.list("offer")? {
        if same(&row, &scope.0) && row["offerId"] == scope.0["offerId"] {
            let n = row["version"].as_u64().ok_or(Error::InvalidRecord)?;
            if Some(n) > version {
                version = Some(n);
                best = Some(Offer(row));
            }
        }
    }
    Ok(best)
}

fn assets(tx: &impl Transaction, scope: &V, inputs: &[V], now: &str) -> Result<Vec<String>> {
    let mut existing = tx.list("asset")?;
    let mut files = vec![];
    for input in inputs {
        if input["publicPreview"] != false
            || input["state"] != "available"
            || string(&input["objectId"]).is_err()
            || !input["byteLength"]
                .as_u64()
                .is_some_and(|n| n <= 9_007_199_254_740_991)
            || !input["checksum"].as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
        {
            return Err(Error::InvalidAsset);
        }
        let id = if let Some(asset) = existing.iter().find(|a| {
            same(a, scope)
                && a["state"] == "available"
                && a["publicPreview"] == false
                && ["objectId", "label", "checksum"]
                    .iter()
                    .all(|k| a[*k] == input[*k])
        }) {
            string(&asset["id"])?.to_owned()
        } else {
            let id = key(json!([
                "collection-asset",
                scope["ownerId"],
                scope["environment"],
                input
            ]));
            let asset = extend(input.clone(), base(scope, &id, now));
            tx.insert("asset", &asset, None)?;
            existing.push(asset);
            id
        };
        if !files.contains(&id) {
            files.push(id)
        }
    }
    Ok(files)
}

/// Accept only reviewed contents prepared for this exact version. Rechecking
/// the latest ID here fences a concurrent publisher during external preparation.
pub fn apply(
    tx: &impl Transaction,
    expected: &Offer,
    prepared: &V,
    at: OffsetDateTime,
) -> Result<()> {
    let mut old = latest(tx, expected)?.ok_or(Error::StaleRevision)?.0;
    if old["id"] != expected.0["id"] {
        return Err(Error::StaleRevision);
    }
    let revision = string(&prepared["revision"])?;
    if old["contentSourceRevision"] == revision {
        return Ok(());
    }
    let now = stamp(at)?;
    let files = assets(tx, &old, array(&prepared["assets"])?, &now)?;
    let id = key(json!([
        "collection-contents",
        old["deploymentId"],
        old["ownerId"],
        old["environment"],
        old["id"],
        revision
    ]));
    let mut next = extend(old.clone(), base(&old, &id, &now));
    next.as_object_mut()
        .ok_or(Error::InvalidRecord)?
        .shift_remove("commandHash");
    next["version"] = json!(
        old["version"]
            .as_u64()
            .filter(|n| *n < 9_007_199_254_740_991)
            .ok_or(Error::InvalidRecord)?
            + 1
    );
    next["collectionRoots"] = json!(array(&prepared["collectionRoots"])?);
    next["contentSourceRevision"] = json!(revision);
    if next["financialOfferVersionId"].is_null() {
        next["financialOfferVersionId"] = old["id"].clone();
    }
    if old["billing"].is_null() {
        next["title"] = json!(string(&prepared["title"])?);
    }
    next["description"] = json!(
        prepared["description"]
            .as_str()
            .ok_or(Error::InvalidRecord)?
    );
    next["files"] = json!(files);
    let mut galleries = vec![];
    for resource in array(&prepared["galleryIds"])? {
        galleries.push(json!({"type":"gallery","resourceId":string(resource)?}));
    }
    next["benefits"] = json!(galleries);
    next["benefits"] = json!(gift::benefits(&old, &next)?);
    old["published"] = json!(false);
    tx.update("offer", &old)?;
    tx.insert("offer", &next, None)?;
    update_access(tx, &next, &now)?;
    audit(
        tx,
        &next,
        "collection-content-worker",
        "collection.contents.updated",
        &id,
        &now,
    )?;
    if array(&next["benefits"])?
        .iter()
        .any(|b| b["type"] == "package")
    {
        gift::package(tx, &next, &key(json!(["package", id])), &now)?;
    }
    Ok(())
}

pub(super) fn update_access(tx: &impl Transaction, next: &V, now: &str) -> Result<()> {
    for (kind, state) in [("purchase", "active"), ("gift", "claimed")] {
        for record in tx.list(kind)? {
            if record["state"] == state && same(&record, next) {
                reconcile(tx, next, kind, record, now)?;
            }
        }
    }
    Ok(())
}

// Benefit fields are scalar strings. Equality includes insertion order
// because their serialized representation participates in the grant ID.
fn same_benefit(left: &V, right: &V) -> bool {
    match (left.as_object(), right.as_object()) {
        (Some(a), Some(b)) => a.iter().eq(b.iter()),
        _ => false,
    }
}

fn reconcile(tx: &impl Transaction, offer: &V, kind: &str, mut record: V, now: &str) -> Result<()> {
    let Some(original) = tx.get("offer", string(&record["offerVersionId"])?)? else {
        return Ok(());
    };
    if !same(&original, offer)
        || original["offerId"] != offer["offerId"]
        || original["billing"].is_null() != offer["billing"].is_null()
    {
        return Ok(());
    }
    let gifted = kind == "gift";
    let field = if gifted { "giftId" } else { "purchaseId" };
    // Payment can precede a claim. Keep grants unassigned until the claim
    // transaction binds the verified buyer. Claimed gifts always have an owner.
    let customer = match record.get("customerId") {
        None if !gifted => None,
        _ => Some(string(&record["customerId"])?.to_owned()),
    };
    let mut grants = vec![];
    let mut period = None;
    for grant in tx.list("entitlement")? {
        if grant[field] != record["id"] {
            continue;
        }
        if !same(&grant, offer) || grant.get("customerId") != record.get("customerId") {
            return Err(Error::ForeignScope);
        }
        if period.is_none() && active(&grant, now)? {
            period = Some(grant.clone())
        }
        grants.push(grant);
    }
    let Some(period) = period else { return Ok(()) };
    let benefits = gift::benefits(&original, offer)?;
    // Stored benefit order participates in the original JSON identity.
    for grant in &mut grants {
        if !benefits.iter().any(|b| same_benefit(b, &grant["benefit"])) {
            grant["state"] = json!("revoked");
            grant["contentRemoved"] = json!(true);
            tx.update("entitlement", grant)?;
        }
    }
    for benefit in benefits {
        let existing = grants
            .iter()
            .find(|g| same_benefit(&g["benefit"], &benefit));
        let mut grant = if let Some(g) = existing {
            g.clone()
        } else {
            let prefix = if gifted { "gift-grant" } else { "grant" };
            let id = key(json!([prefix, record["id"], benefit]));
            let mut g = extend(
                base(&record, &id, now),
                json!({
                    "source":if gifted{"manual"}else{"payment"},
                    "benefit":benefit,"startsAt":period["startsAt"],"state":"active"
                }),
            );
            if let Some(customer) = &customer {
                g["customerId"] = json!(customer);
            }
            g[field] = record["id"].clone();
            if gifted {
                g["reason"] = json!(format!("Gift: {}", string(&offer["title"])?));
            }
            if !period["endsAt"].is_null() {
                g["endsAt"] = period["endsAt"].clone();
            }
            g
        };
        if grant["contentRemoved"] == true {
            grant["state"] = json!("active");
            grant
                .as_object_mut()
                .ok_or(Error::InvalidRecord)?
                .shift_remove("contentRemoved");
        }
        grant["assetIds"] = gift::asset_ids(tx, offer, &benefit, now)?;
        grant["updatedAt"] = json!(now);
        if existing.is_some() {
            tx.update("entitlement", &grant)?
        } else {
            tx.insert("entitlement", &grant, None)?;
            grants.push(grant)
        }
    }
    record["contentOfferVersionId"] = offer["id"].clone();
    tx.update(kind, &record)?;
    if let Some(customer) = customer {
        gift::queue_roles(tx, &record, &customer, now)?;
    }
    Ok(())
}

fn audit(
    tx: &impl Transaction,
    scope: &V,
    actor: &str,
    action: &str,
    resource: &str,
    now: &str,
) -> Result<()> {
    let mut row = extend(
        base(scope, &Uuid::new_v4().to_string(), now),
        json!({"actorId":actor,"action":action,"resourceId":resource}),
    );
    if let Some(reason) = action.strip_prefix("operations.") {
        row["reason"] = json!(reason);
    }
    tx.insert("audit", &row, None)
}

/// Record a failed refresh in a separate transaction after rollback.
pub fn failed(tx: &impl Transaction, candidate: &Offer, at: OffsetDateTime) -> Result<()> {
    operational_issue(
        tx,
        &candidate.0,
        "collection_content_refresh_failed",
        string(&candidate.0["id"])?,
        at,
    )
}

/// Persist a rate-limited diagnostic and a daily notice. Supply a stable
/// error code and correlation ID only, never provider payloads or secrets.
pub fn operational_issue(
    tx: &impl Transaction,
    scope: &V,
    code: &str,
    resource: &str,
    at: OffsetDateTime,
) -> Result<()> {
    if code.is_empty()
        || code.len() > 80
        || !code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        || resource.is_empty()
    {
        return Err(Error::InvalidRecord);
    }

    if scope["deploymentId"] != tx.deployment() {
        return Err(Error::ForeignScope);
    }
    let now = stamp(at)?;
    let correlation = key(json!([scope["ownerId"], scope["environment"], code]));
    let id = key(json!(["rate", "operational_alert", correlation]));
    let prior = tx.get("rate", &id)?;
    let mut window = now.clone();
    let mut count = 1;
    if let Some(row) = &prior {
        let start = string(&row["windowAt"])?;
        let parsed = OffsetDateTime::parse(start, &time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::InvalidRecord)?;
        if at - parsed < time::Duration::minutes(15) {
            window = start.to_owned();
            count = row["count"]
                .as_u64()
                .and_then(|n| n.checked_add(1))
                .ok_or(Error::InvalidRecord)?;
        }
    }
    let system = json!({"deploymentId":tx.deployment(),"ownerId":"system","environment":"live"});
    let rate = extend(
        base(&system, &id, &now),
        json!({"count":count,"windowAt":window}),
    );
    if prior.is_some() {
        tx.update("rate", &rate)?
    } else {
        tx.insert("rate", &rate, None)?
    }
    if count == 1 {
        audit(
            tx,
            scope,
            "system",
            &format!("operations.{code}"),
            resource,
            &now,
        )?;
        let dedup = key(json!([
            "operational-alert",
            scope["ownerId"],
            at.unix_timestamp().div_euclid(86400)
        ]));
        let job = key(json!([
            "job",
            tx.deployment(),
            scope["ownerId"],
            scope["environment"],
            "creator_notice",
            dedup
        ]));
        gift::queue(tx, scope, "creator_notice", resource, &job, &now)?;
    }
    Ok(())
}

/// Storage and policy callbacks must use the supplied deployment, owner and
/// environment. The guard is held until the prepared version commits or fails.
pub trait CollectionSource {
    type Guard;
    fn lock(&mut self, scope: &V) -> Result<Self::Guard>;
    fn assert_eligible(&mut self, current: &V) -> Result<()>;
    fn prepare(&mut self, current: &V) -> Result<Option<V>>;
}

/// Hold the scoped lock through preparation and commit. Preserve the last
/// committed contents on failure and durably record the failed refresh.
pub fn run(
    repo: &mut impl member::Repository,
    offers: Vec<Offer>,
    source: &mut impl CollectionSource,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<()> {
    for offer in offers {
        let mut refresh_one = || -> Result<()> {
            let _guard = source.lock(offer.row())?;
            let Some(current) = repo.transaction(|tx| latest(tx, &offer))? else {
                return Ok(());
            };
            source.assert_eligible(current.row())?;
            let Some(prepared) = source.prepare(current.row())? else {
                return Ok(());
            };
            if prepared["revision"].is_string()
                && prepared["revision"] == current.row()["contentSourceRevision"]
            {
                return Ok(());
            }
            repo.transaction(|tx| apply(tx, &current, &prepared, clock()))
        };
        if refresh_one().is_err() {
            repo.transaction(|tx| failed(tx, &offer, clock()))?;
        }
    }
    Ok(())
}
