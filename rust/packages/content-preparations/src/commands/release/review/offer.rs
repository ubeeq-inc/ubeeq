//! Resolve one current, host-authorized offer for protected content. Neither
//! the route body nor a saved preset can provide the authorization snapshot.
use super::{
    Evidence, Failure, Result, Studio, Value, bound_target, fingerprint, issue, list, unavailable,
    wrong_home,
};

fn unbound() -> Failure {
    issue(
        "offering_unavailable",
        "Publish the configured premium gallery offer before releasing its protected contents.",
    )
}

fn terms_changed() -> Failure {
    issue(
        "offering_terms_changed",
        "Publish and review an offering version matching these proposed price, licence and download terms before releasing protected content.",
    )
}

// Draft validation restricts fractions to two places and excludes fractions
// for JPY. Convert the decimal string directly to exact minor units.
fn amount(terms: &Value) -> Option<u64> {
    let decimal = terms["amount"].as_str()?;
    let (whole, fraction) = decimal.split_once('.').unwrap_or((decimal, ""));
    let major = whole.parse::<u64>().ok()?;
    if terms["currency"] == "JPY" {
        return fraction.is_empty().then_some(major);
    }
    let minor = match fraction.as_bytes() {
        [] => 0,
        [a] if a.is_ascii_digit() => u64::from(a - b'0') * 10,
        [a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            u64::from(a - b'0') * 10 + u64::from(b - b'0')
        }
        _ => return None,
    };
    major.checked_mul(100)?.checked_add(minor)
}

fn commerce(view: &impl Studio, draft: &Value, offer: &Value, id: &str) -> Result<()> {
    let snapshot = &offer["snapshot"];
    let current = &snapshot["offer"];
    let connection = &snapshot["connection"];
    if !snapshot.is_object() {
        return Err(issue(
            "offering_unavailable",
            "Choose a current purchase or subscription offer.",
        ));
    }
    if id.is_empty()
        || offer["id"] != id
        || current["id"] != id
        || current["ownerId"] != view.scope().creator
        || current["published"] != true
        || wrong_home(view, snapshot)
        || wrong_home(view, current)
        || wrong_home(view, connection)
        || current["connectionId"].as_str().is_none_or(str::is_empty)
        || current["connectionId"] != connection["id"]
        || !matches!(current["environment"].as_str(), Some("sandbox" | "live"))
        || current["version"]
            .as_u64()
            .is_none_or(|version| version == 0)
        || connection
            .get("merchantId")
            .is_some_and(|merchant| merchant != &current["merchantId"])
    {
        return Err(unbound());
    }
    let settings = &draft["settings"];
    if let Some(binding) = settings.get("commerceOffer")
        && (binding["id"] != id || binding["environment"] != current["environment"])
    {
        return Err(unbound());
    }
    let benefits = current["benefits"].as_array().ok_or_else(unbound)?;
    let previews = list(&draft["previews"])?;
    let mut full = list(&draft["units"])?
        .iter()
        .filter(|unit| {
            unit["kind"] == "collection"
                && !previews
                    .iter()
                    .any(|p| p["previewCollectionId"] == unit["id"])
        })
        .peekable();
    if full.peek().is_none()
        || full.any(|c| {
            !benefits
                .iter()
                .any(|b| b["type"] == "gallery" && b["resourceId"] == c["id"])
        })
    {
        return Err(issue(
            "offering_scope_mismatch",
            "The reviewed offering must include this exact Collection or Volume.",
        ));
    }
    if let Some(terms) = settings.get("commerce").filter(|t| !t.is_null()) {
        let has = |kind: &str| benefits.iter().any(|b| b["type"] == kind);
        if current["currency"] != terms["currency"]
            || current["amountMinor"] != amount(terms).ok_or_else(terms_changed)?
            || current["terms"] != terms["terms"]
            || current["supportEmail"] != terms["supportEmail"]
            || current["billing"].is_null() == (terms["kind"] == "subscription")
            || current.get("billing") != terms.get("billing")
            || terms["downloads"] != has("download")
            || terms["packageDownload"] != has("package")
        {
            return Err(terms_changed());
        }
    }
    Ok(())
}

pub(super) fn capture(
    view: &impl Studio,
    host: &impl Evidence,
    draft: &Value,
) -> Result<Option<String>> {
    if draft["settings"]["access"] != "premium" {
        return Ok(None);
    }
    let units = list(&draft["units"])?;
    let galleries = list(&draft["previews"])?;
    let gallery = galleries
        .iter()
        .find_map(|p| p["previewCollectionId"].as_str())
        .ok_or_else(unavailable)?;
    let collection = units
        .iter()
        .find(|u| u["kind"] == "collection" && u["id"] != gallery)
        .ok_or_else(unbound)?;
    let reference = units
        .iter()
        .find(|u| u["kind"] == "collection" && u["id"] == gallery)
        .ok_or_else(unavailable)?;
    let preview = bound_target(view, reference)?;
    if wrong_home(view, &preview)
        || galleries
            .iter()
            .any(|p| p["previewCollectionId"] != gallery)
        || !matches!(preview["status"].as_str(), Some("draft" | "published"))
        || preview["category"] != "free_preview"
        || !preview["relationships"]["premiumCollectionIds"]
            .as_array()
            .is_some_and(|ids| ids.contains(&collection["id"]))
    {
        return Err(unavailable());
    }
    let id = draft["settings"]["offerId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(unbound)?;
    let offer = host.collection_offer(id)?.ok_or_else(unbound)?;
    if wrong_home(view, &offer)
        || offer["creatorId"] != view.scope().creator
        || offer["visibility"] != "premium"
        || !offer["deletion"].is_null()
        || offer["status"] != "published"
    {
        return Err(unbound());
    }
    if let Some(id) = id.strip_prefix("commerce:") {
        commerce(view, draft, &offer, id)?;
    } else if offer["groupingId"] != id {
        return Err(unbound());
    }
    Ok(Some(fingerprint(&offer)))
}

#[cfg(test)]
mod tests {
    use super::amount;
    use serde_json::json;

    #[test]
    fn minor_units_preserve_validated_decimal_precision() {
        for (decimal, minor) in [
            ("0.01", 1),
            ("1.1", 110),
            ("0007", 700),
            ("9999999999.99", 999_999_999_999),
        ] {
            assert_eq!(
                amount(&json!({"amount":decimal,"currency":"USD"})),
                Some(minor)
            );
        }
        assert_eq!(amount(&json!({"amount":"500","currency":"JPY"})), Some(500));
        for (decimal, currency) in [
            ("5.1", "JPY"),
            ("1.001", "USD"),
            ("18446744073709551615", "CAD"),
        ] {
            assert_eq!(amount(&json!({"amount":decimal,"currency":currency})), None);
        }
    }
}
