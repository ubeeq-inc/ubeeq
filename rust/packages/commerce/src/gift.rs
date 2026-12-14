use super::*;

fn period_end(at: OffsetDateTime, months: u64) -> Result<String> {
    if !(1..=120).contains(&months) {
        return Err(Error::InvalidRecord);
    }
    let utc = at.to_offset(time::UtcOffset::UTC);
    let index = utc.month() as i32 - 1 + months as i32;
    let year = utc.year() + index / 12;
    let month = Month::try_from((index % 12 + 1) as u8).map_err(|_| Error::InvalidRecord)?;
    let day = utc.day().min(month.length(year));
    let date = Date::from_calendar_date(year, month, day).map_err(|_| Error::InvalidRecord)?;
    stamp(utc.replace_date(date))
}

fn contents(tx: &impl Transaction, offer: &V) -> Result<V> {
    string(&offer["offerId"])?;
    let mut latest = offer.clone();
    for row in tx.list("offer")? {
        if same(&row, offer)
            && row["offerId"] == offer["offerId"]
            && row["billing"].is_null() == offer["billing"].is_null()
            && row["version"].as_u64() > latest["version"].as_u64()
        {
            latest = row
        }
    }
    if !offer["billing"].is_null()
        || !offer["collectionRoots"].is_null()
        || !latest["collectionRoots"].is_null()
    {
        Ok(latest)
    } else {
        Ok(offer.clone())
    }
}
pub(super) fn benefits(offer: &V, current: &V) -> Result<Vec<V>> {
    let list = array(&current["benefits"])?;
    if current["collectionRoots"].is_null() {
        return Ok(list.to_vec());
    }
    let original = array(&offer["benefits"])?;
    let mut out: Vec<_> = list
        .iter()
        .filter(|b| b["type"] == "gallery")
        .cloned()
        .collect();
    if original.iter().any(|b| b["type"] == "download") {
        for file in array(&current["files"])? {
            out.push(json!({"type":"download","resourceId":file}));
        }
    }
    out.extend(
        original
            .iter()
            .filter(|b| b["type"] == "package" || b["type"] == "discord_role")
            .cloned(),
    );
    Ok(out)
}

pub(super) fn queue(
    tx: &impl Transaction,
    scope: &V,
    kind: &str,
    reference: &str,
    id: &str,
    now: &str,
) -> Result<()> {
    if tx.get("job", id)?.is_none() {
        tx.insert("job",&extend(base(scope,id,now),json!({"kind":kind,"referenceId":reference,"state":"pending","attempts":0,"dueAt":now})),None)?;
    }
    Ok(())
}
pub(super) fn package(tx: &impl Transaction, offer: &V, id: &str, now: &str) -> Result<()> {
    if tx.get("package", id)?.is_some() {
        return Ok(());
    }
    tx.insert(
        "package",
        &extend(
            base(offer, id, now),
            json!({"offerVersionId":offer["id"],"assetId":id,"state":"preparing"}),
        ),
        None,
    )?;
    tx.insert("asset",&extend(base(offer,id,now),json!({"label":format!("{}.zip",string(&offer["title"])?),"contentType":"application/zip","byteLength":0,"checksum":"0".repeat(64),"objectId":"","publicPreview":false,"state":"preparing"})),None)?;
    let job = key(json!([
        "job",
        offer["deploymentId"],
        offer["ownerId"],
        offer["environment"],
        "package",
        id
    ]));
    queue(tx, offer, "package", id, &job, now)
}

pub(super) fn asset_ids(tx: &impl Transaction, current: &V, benefit: &V, now: &str) -> Result<V> {
    let package_id = key(json!(["package", current["id"]]));
    let resource = string(&benefit["resourceId"])?;
    let assets = match string(&benefit["type"])? {
        "gallery" => json!(array(&current["files"])?),
        "download" => json!([resource]),
        "package" => {
            package(tx, current, &package_id, now)?;
            json!([package_id])
        }
        "discord_role" => json!([]),
        _ => return Err(Error::InvalidRecord),
    };
    Ok(assets)
}
pub(super) fn queue_roles(
    tx: &impl Transaction,
    scope: &V,
    customer: &str,
    now: &str,
) -> Result<()> {
    let owned = |r: &V| r["customerId"] == customer && same(r, scope);
    if tx
        .list("entitlement")?
        .iter()
        .any(|g| owned(g) && g["benefit"]["type"] == "discord_role")
        || tx.list("discordRole")?.iter().any(owned)
    {
        queue(
            tx,
            scope,
            "discord",
            customer,
            &Uuid::new_v4().to_string(),
            now,
        )?;
    }
    Ok(())
}

pub(super) fn claim(
    tx: &impl Transaction,
    member: &V,
    mut gift: V,
    at: OffsetDateTime,
    now: &str,
) -> Result<()> {
    let Some(offer) = tx.get("offer", string(&gift["offerVersionId"])?)? else {
        return Ok(());
    };
    if !same(&offer, &gift) || gift["deploymentId"] != tx.deployment() {
        return Err(Error::ForeignScope);
    }
    let current = contents(tx, &offer)?;
    let customer = string(&member["id"])?;
    gift["customerId"] = json!(customer);
    gift["state"] = json!("claimed");
    gift["claimedAt"] = json!(now);
    gift["contentOfferVersionId"] = current["id"].clone();
    if !gift["months"].is_null() {
        gift["endsAt"] = json!(period_end(
            at,
            gift["months"].as_u64().ok_or(Error::InvalidRecord)?
        )?);
    }
    tx.update("gift", &gift)?;
    for benefit in benefits(&offer, &current)? {
        let assets = asset_ids(tx, &current, &benefit, now)?;
        let id = key(json!(["gift-grant", gift["id"], benefit]));
        let mut grant = extend(
            base(&gift, &id, now),
            json!({"customerId":customer,"giftId":gift["id"],"source":"manual","reason":format!("Gift: {}",string(&offer["title"])?),"benefit":benefit,"assetIds":assets,"startsAt":now,"state":"active"}),
        );
        if !gift["endsAt"].is_null() {
            grant["endsAt"] = gift["endsAt"].clone()
        }
        tx.insert("entitlement", &grant, None)?;
    }
    queue_roles(tx, &gift, customer, now)?;
    tx.insert(
        "audit",
        &extend(
            base(&gift, &Uuid::new_v4().to_string(), now),
            json!({"actorId":member["subjectId"],"action":"gift.claim","resourceId":gift["id"]}),
        ),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;
    #[test]
    fn periods_clamp_to_the_last_utc_day() {
        assert_eq!(
            period_end(datetime!(2024-02-01 01:45 +2), 1).unwrap(),
            "2024-02-29T23:45:00.000Z"
        );
        assert_eq!(
            period_end(datetime!(2024-02-29 23:45 UTC), 12).unwrap(),
            "2025-02-28T23:45:00.000Z"
        );
        assert_eq!(
            period_end(datetime!(2024-12-31 12:00 UTC), 120).unwrap(),
            "2034-12-31T12:00:00.000Z"
        );
        for months in [0, 121] {
            assert_eq!(
                period_end(datetime!(2024-01-01 00:00 UTC), months),
                Err(Error::InvalidRecord)
            );
        }
    }
}
