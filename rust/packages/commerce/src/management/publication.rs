//! Publish in one transaction after the host has authorized the creator
//! and checked the current catalogue, environment and safety policy.
use super::*;
use std::collections::HashSet;
pub type Failure = (u16, &'static str);
pub type Response = std::result::Result<V, Failure>;

fn text(v: &V, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= max)
}
fn unique(v: &V) -> Option<Vec<String>> {
    let mut seen = HashSet::new();
    let mut ids = vec![];
    for raw in v.as_array()? {
        let id = raw.as_str().filter(|s| !s.is_empty())?;
        if seen.insert(id) {
            ids.push(id.to_owned());
        }
    }
    Some(ids)
}
/// Check the command before performing catalogue lookups.
pub fn validate(v: &V) -> std::result::Result<(), Failure> {
    let bad = (400, "invalid_offer");
    exponent(&v["currency"])?;
    let slug = v["slug"].as_str().ok_or(bad)?;
    if slug.is_empty()
        || slug.len() > 100
        || slug.starts_with('-')
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !text(&v["title"], 300)
        || !text(&v["terms"], 10000)
        || !matches!(v["amountMinor"].as_u64(), Some(1..=9007199254740991))
        || !matches!(v["benefits"].as_array().map(Vec::len), Some(1..=2000))
        || !matches!(v["files"].as_array().map(Vec::len), Some(0..=1000))
        || v.get("previews").is_some_and(|p| !p.is_array())
        || v.get("durationSeconds")
            .is_some_and(|d| !matches!(d.as_u64(), Some(1..=315360000)))
        || v.get("description")
            .is_some_and(|d| !d.is_string() && !d.is_null())
        || ["offerId", "connectionId", "contentSourceRevision"]
            .iter()
            .any(|k| v.get(*k).is_some_and(|s| !text(s, 10000)))
    {
        return Err(bad);
    }
    if v.get("collectionRoots")
        .is_some_and(|r| unique(r).is_none())
    {
        return Err((400, "invalid_collection_roots"));
    }
    if let Some(b) = v.get("billing") {
        if !matches!(b.as_str(), Some("month" | "year")) {
            return Err((400, "invalid_subscription_interval"));
        }
        if v.get("durationSeconds").is_some() || v.get("external").is_some() {
            return Err((400, "invalid_subscription_configuration"));
        }
    }
    validate_email(v["supportEmail"].as_str().unwrap_or_default())
        .map_err(|_| (400, "invalid_email"))?;
    if let Some(e) = v.get("external") {
        let invalid = (400, "invalid_external_link");
        let u = url::Url::parse(e["url"].as_str().ok_or(invalid)?).map_err(|_| invalid)?;
        if u.scheme() != "https"
            || !matches!(
                u.host_str(),
                Some("paypal.com" | "www.paypal.com" | "paypal.me" | "www.paypal.me")
            )
            || !u.username().is_empty()
            || u.password().is_some()
            || !text(&e["mappingId"], 200)
            || e.as_object()
                .unwrap()
                .keys()
                .any(|k| !matches!(k.as_str(), "url" | "mappingId"))
        {
            return Err(invalid);
        }
    }
    if let Some(r) = v.get("requestId") {
        if !r.as_str().is_some_and(|s| {
            (8..=200).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        }) {
            return Err((400, "invalid_idempotency_key"));
        }
    }
    Ok(())
}
pub(super) fn accepts_checkouts(app: &V) -> bool {
    app["drainingUntil"].is_null()
        && app["acceptsCheckouts"] == true
        && matches!(app["state"].as_str(), Some("configured" | "verified"))
}

impl Manager<'_> {
    /// Resolve the connection before media preparation. Publication checks
    /// the pinned ID again against the transaction's current connection map.
    pub fn payment_connection(
        &self,
        tx: &impl Transaction,
        connections: &V,
        v: &V,
    ) -> Result<Response> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        if !matches!(v["environment"].as_str(), Some("live" | "sandbox")) {
            return Ok(Err((400, "invalid_scope")));
        }
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":self.0.owner,"environment":v["environment"]});
        let mut apps = connections
            .as_object()
            .ok_or(Error::InvalidRecord)?
            .iter()
            .filter(|(id, a)| {
                a["id"] == id.as_str()
                    && same(a, &scope)
                    && accepts_checkouts(a)
                    && (v["connectionId"].is_null() || a["id"] == v["connectionId"])
            });
        let Some((_, app)) = apps.next() else {
            return Ok(Err((409, "payment_connection_unavailable")));
        };
        if apps.next().is_some() {
            return Ok(Err((409, "payment_connection_selection_required")));
        }
        Ok(Ok(app["id"].clone()))
    }
    /// Supply the transaction's complete connection map. Selection and version
    /// replacement must observe the same snapshot as the write.
    pub fn publish(
        &self,
        tx: &impl Transaction,
        connections: &V,
        v: &V,
        now: OffsetDateTime,
    ) -> Result<Response> {
        let selected = match self.payment_connection(tx, connections, v)? {
            Ok(id) => id,
            Err(reason) => return Ok(Err(reason)),
        };
        let app = &connections[string(&selected)?];
        let scope = json!({"deploymentId":tx.deployment(),"ownerId":self.0.owner,"environment":v["environment"]});
        if let Err(code) = validate(v) {
            return Ok(Err(code));
        }
        let random = || Uuid::new_v4().to_string();
        let hash = key(v.clone());
        let id = if let Some(request) = v.get("requestId") {
            let id = key(json!(["offer-command", scope, request]));
            if let Some(prior) = tx.get("offer", &id)? {
                if !same(&prior, &scope) || prior["id"] != id {
                    return Err(Error::ForeignScope);
                }
                return Ok(if prior["commandHash"] == hash {
                    Ok(prior)
                } else {
                    Err((409, "idempotency_conflict"))
                });
            }
            id
        } else {
            random()
        };
        let series = v["offerId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(random);
        let mut versions = vec![];
        let mut conflict = false;
        let mut version = 1;
        for o in tx.list("offer")?.into_iter().filter(|o| same(o, &scope)) {
            if o["offerId"] == series {
                version = version.max(
                    o["version"]
                        .as_u64()
                        .and_then(|n| n.checked_add(1))
                        .ok_or(Error::InvalidRecord)?,
                );
                versions.push(o);
            } else if o["slug"] == v["slug"] {
                conflict = true;
            }
        }
        if v.get("offerId").is_some() && versions.is_empty() {
            return Ok(Err((404, "offer_not_found")));
        }
        if conflict {
            return Ok(Err((409, "offer_slug_conflict")));
        }
        let invalid = (400, "invalid_offer_asset");
        let (Some(files), Some(previews)) = (
            unique(&v["files"]),
            unique(v.get("previews").unwrap_or(&json!([]))),
        ) else {
            return Ok(Err(invalid));
        };
        for (ids, public) in [(&files, false), (&previews, true)] {
            for asset in ids {
                if !tx.get("asset", asset)?.is_some_and(|a| {
                    same(&a, &scope)
                        && a["id"] == *asset
                        && a["state"] == "available"
                        && a["publicPreview"] == public
                }) {
                    return Ok(Err(invalid));
                }
            }
        }
        for b in array(&v["benefits"])? {
            if !text(&b["resourceId"], 200) {
                return Ok(Err((400, "invalid_benefit")));
            }
            match b["type"].as_str() {
                Some("download") if !files.iter().any(|f| b["resourceId"] == *f) => {
                    return Ok(Err((400, "download_not_in_snapshot")));
                }
                Some("gallery") if files.is_empty() => return Ok(Err((400, "empty_gallery"))),
                Some("discord_role") => {
                    if !tx.list("guild")?.iter().any(|g| {
                        same(g, &scope)
                            && g["guildId"] == b["guildId"]
                            && g["roleIds"]
                                .as_array()
                                .is_some_and(|r| r.contains(&b["roleId"]))
                    }) {
                        return Ok(Err((400, "discord_role_not_configured")));
                    }
                }
                Some("gallery" | "download" | "package") => (),
                _ => return Ok(Err((400, "invalid_benefit"))),
            }
        }
        let at = stamp(now)?;
        let mut row = extend(
            base(&scope, &id, &at),
            json!({"offerId":series,"version":version,"description":v["description"].as_str().unwrap_or_default(),"supportEmail":string(&v["supportEmail"])?.to_lowercase(),"connectionId":app["id"],"merchantId":app["merchantId"].as_str().unwrap_or_default(),"files":files,"previews":previews,"published":true}),
        );
        for k in [
            "slug",
            "title",
            "currency",
            "amountMinor",
            "benefits",
            "terms",
            "billing",
            "durationSeconds",
            "external",
        ] {
            if let Some(value) = v.get(k) {
                row[k] = value.clone();
            }
        }
        if v.get("requestId").is_some() {
            row["commandHash"] = json!(hash);
        }
        if let Some(roots) = unique(&v["collectionRoots"]) {
            row["collectionRoots"] = json!(roots);
            if let Some(rev) = v.get("contentSourceRevision") {
                row["contentSourceRevision"] = rev.clone();
            }
        }
        for mut old in versions {
            old["published"] = json!(false);
            tx.update("offer", &old)?;
        }
        tx.insert(
            "offer",
            &row,
            Some(&key(json!(["offer-version", scope, series, version]))),
        )?;
        tx.insert(
            "audit",
            &extend(
                base(&scope, &random(), &at),
                json!({"actorId":self.0.subject,"action":"offer.publish","resourceId":id}),
            ),
            None,
        )?;
        if !row["billing"].is_null() || !row["collectionRoots"].is_null() {
            refresh::update_access(tx, &row, &at)?;
        }
        if array(&row["benefits"])?
            .iter()
            .any(|b| b["type"] == "package")
        {
            gift::package(tx, &row, &key(json!(["package", id])), &at)?;
        }
        Ok(Ok(row))
    }
}

fn exponent(currency: &V) -> std::result::Result<usize, Failure> {
    if !matches!(
        currency.as_str(),
        Some(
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
    ) {
        return Err((400, "unsupported_currency"));
    }
    Ok(
        if matches!(currency.as_str(), Some("JPY" | "HUF" | "TWD")) {
            0
        } else {
            2
        },
    )
}
/// Exact decimal conversion, including zero-decimal settlement currencies.
pub fn amount_to_minor(amount: &str, currency: &V) -> std::result::Result<u64, Failure> {
    let digits = exponent(currency)?;
    let invalid = (400, "invalid_amount");
    let (whole, fraction) = match amount.split_once('.') {
        Some((_, "")) => return Err(invalid),
        Some(pair) => pair,
        None => (amount, ""),
    };
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(invalid);
    }
    if fraction.bytes().skip(digits).any(|b| b != b'0') {
        return Err((400, "invalid_amount_precision"));
    }
    whole
        .bytes()
        .chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(digits))
        .try_fold(0u64, |n, b| {
            let v = n * 10 + u64::from(b - b'0');
            (v <= 9007199254740991).then_some(v).ok_or(invalid)
        })
}
#[test]
fn exact_amount() {
    assert_eq!(amount_to_minor("2.0100", &json!("USD")), Ok(201));
    assert_eq!(
        amount_to_minor("2.01", &json!("JPY")),
        Err((400, "invalid_amount_precision"))
    );
    assert_eq!(amount_to_minor("2.00", &json!("JPY")), Ok(2));
    for invalid in ["1e2", "-2", "1.", ".5", "90071992547409.92"] {
        assert_eq!(
            amount_to_minor(invalid, &json!("USD")),
            Err((400, "invalid_amount"))
        )
    }
}
