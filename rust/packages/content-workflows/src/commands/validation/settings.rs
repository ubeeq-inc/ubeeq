use super::*;
fn amount(s: &str, jpy: bool) -> bool {
    let (whole, frac) = match s.split_once('.') {
        Some((_, _)) if jpy => return false,
        Some((w, f)) if (1..=2).contains(&f.len()) => (w, f),
        Some(_) => return false,
        None => (s, ""),
    };
    (1..=10).contains(&whole.len())
        && whole
            .bytes()
            .chain(frac.bytes())
            .all(|v| v.is_ascii_digit())
        && whole.bytes().chain(frac.bytes()).any(|v| v != b'0')
}
fn commerce(c: &Value) -> Result<()> {
    if !choice(&c["kind"], "purchase subscription")
        || !c["amount"]
            .as_str()
            .is_some_and(|s| amount(s, c["currency"] == "JPY"))
        || !choice(&c["currency"], "USD CAD EUR GBP AUD JPY")
        || !string(&c["terms"], 0, 10_000)
        || !string(&c["supportEmail"], 0, 254)
        || !c["downloads"].is_boolean()
        || !c["packageDownload"].is_boolean()
        || c["futureAdditions"] != "included"
        || (c["kind"] == "subscription" && !choice(&c["billing"], "month year"))
        || !optional(c, "planName", 0, 127)
    {
        return Err(invalid("Choose supported reusable purchase terms."));
    }
    Ok(())
}
fn values(row: &Value) -> Result<()> {
    for (name, v) in row
        .as_object()
        .ok_or_else(|| invalid("Choose metadata defaults."))?
    {
        let error = match name.as_str() {
            "tags" | "matureClassification" => {
                (!list(v, 100, 0, 100)).then_some("Choose bounded metadata lists.")
            }
            "matureLevel" => (!choice(v, "moderate strict")).then_some("Choose a maturity level."),
            "displayResolution" => (!v.is_null()
                && !matches!(
                    revision(v),
                    Some(400 | 600 | 800 | 900 | 1024 | 1280 | 1600 | 1920)
                ))
            .then_some("Choose a supported display width."),
            "isMature" | "isAiGenerated" | "noAi" | "allowFreeDownload" | "addWatermark"
            | "allowComments" => {
                (!v.is_boolean()).then_some("Choose enabled or disabled metadata defaults.")
            }
            _ => Some("Choose reusable metadata fields."),
        };
        if let Some(message) = error {
            return Err(invalid(message));
        }
    }
    Ok(())
}
fn metadata(m: &Value) -> Result<()> {
    for pattern in [m.get("titlePattern"), m.get("descriptionPattern")]
        .into_iter()
        .flatten()
    {
        if !string(pattern, 0, 10_000)
            || pattern.as_str().is_some_and(|s| {
                s.split_inclusive('}').any(|word| {
                    word.ends_with('}')
                        && word.split_once('{').is_some_and(|(_, rest)| {
                            !matches!(rest, "title}" | "description}" | "creator}")
                        })
                })
            })
        {
            return Err(invalid(
                "Use title, description or creator variables in metadata patterns.",
            ));
        }
    }
    let overrides = m["overrides"]
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or_else(|| invalid("Choose bounded destination defaults."))?;
    values(&m["shared"])?;
    for entry in overrides {
        if !string(&entry["destination"], 0, 100)
            || !optional(entry, "accountId", 0, 200)
            || entry
                .get("targetIds")
                .is_some_and(|v| !list(v, 100, 1, 200))
        {
            return Err(invalid("Choose creator-bound metadata destinations."));
        }
        values(&entry["values"])?;
    }
    Ok(())
}
fn distinct(a: &Value) -> bool {
    a.as_array().is_some_and(|ids| {
        ids.iter()
            .filter_map(Value::as_str)
            .collect::<BTreeSet<_>>()
            .len()
            == ids.len()
    })
}
// A reusable draft may leave the media list empty, but every selection
// needs a text alternative. Never interpolate or echo arbitrary expressions.
fn description(selection: &Value) -> Result<()> {
    let check = |v: &Value| -> Result<()> {
        let mut text = v
            .as_str()
            .ok_or_else(|| invalid("Use text for the media description."))?;
        let syntax = || invalid("Use fixed {{variable.name}} substitutions without expressions.");
        while let Some((prefix, rest)) = text.split_once("{{") {
            let (name, tail) = rest.split_once("}}").ok_or_else(syntax)?;
            if prefix.contains("}}")
                || !matches!(
                    name,
                    "collection.title"
                        | "collection.description"
                        | "creator.name"
                        | "release.kind"
                        | "release.newWorkCount"
                        | "release.totalPublishedWorkCount"
                        | "release.publishedAt"
                        | "primaryLink.url"
                        | "primaryLink.label"
                        | "series.name"
                        | "release.label"
                )
            {
                return Err(syntax());
            }
            text = tail;
        }
        if text.contains("}}") {
            return Err(syntax());
        }
        Ok(())
    };
    check(&selection["altText"])?;
    if let Some(caption) = selection.get("caption") {
        check(caption)?
    }
    Ok(())
}
fn media(m: &Value) -> Result<()> {
    if !choice(&m["mode"], "cover none managed_previews") {
        return Err(invalid("Select a cover, managed previews, or no media."));
    }
    // An empty selection is allowed while the Creator is editing.
    if m["mode"] == "managed_previews" {
        let assets = m["assets"].as_array().ok_or_else(damaged)?;
        if assets.len() > 50
            || assets
                .iter()
                .filter_map(|a| a["assetId"].as_str())
                .collect::<BTreeSet<_>>()
                .len()
                != assets.len()
        {
            return Err(invalid(
                "Select a bounded set of distinct managed preview assets.",
            ));
        }
        for asset in assets {
            if asset["assetId"].as_str().is_none_or(|id| {
                id.is_empty()
                    || id.trim() != id
                    || id.encode_utf16().count() > 1000
                    || id.bytes().any(|c| c.is_ascii_control())
            }) {
                return Err(invalid("A bounded, nonempty identity is required."));
            }
            description(asset)?;
        }
    } else if m["mode"] == "cover" {
        description(m)?
    }
    Ok(())
}
fn announcement(a: &Value) -> Result<()> {
    let ids = &a["destinationIds"];
    if !choice(&a["mode"], "off draft after_publication")
        || !list(ids, 20, 1, 200)
        || !distinct(ids)
        || !matches!(a["delayMs"].as_u64(), Some(0..=31_536_000_000))
        || a.get("followUpDelayMs")
            .is_some_and(|d| !matches!(d.as_u64(), Some(600_000..=31_536_000_000)))
    {
        return Err(invalid("Invalid announcement preparation."));
    }
    if let Some(f) = a.get("followUp") {
        if !list(&f["destinationIds"], usize::MAX, 1, 200) {
            return Err(invalid("Choose valid follow-up destination references."));
        }
        if f.get("mediaRequirement")
            .is_some_and(|r| r != "select_managed_previews")
        {
            return Err(invalid("Choose a supported follow-up media requirement."));
        }
        if !list(&f["destinationIds"], 100, 1, 200)
            || !distinct(&f["destinationIds"])
            || f["destinationIds"] == json!([])
        {
            return Err(invalid(
                "Select distinct announcement destinations before enabling this trigger.",
            ));
        }
        media(&f["media"])?;
    }
    if let Some(m) = a.get("media") {
        media(m)?
    }
    if a.get("mediaRequirement")
        .is_some_and(|r| r != "select_managed_previews")
    {
        return Err(invalid(
            "Choose a supported announcement media requirement.",
        ));
    }
    Ok(())
}

pub(super) fn validate(s: &Value) -> Result<()> {
    let destinations = s["publishDestinations"].as_array();
    if !choice(&s["access"], "private free premium members")
        || !s["discovery"].is_boolean()
        || !choice(&s["preview"], "none uploaded generated")
        || !s["previewWatermark"].is_boolean()
        || !matches!(revision(&s["previewMaxWidth"]), Some(64..=10_000))
        || destinations.is_none_or(|ds| ds.len() > 20)
    {
        return Err(invalid("Invalid content preparation settings."));
    }
    for d in destinations.into_iter().flatten() {
        if !string(&d["destination"], 1, 100)
            || !choice(&d["representation"], "full preview link")
            || d.get("imageVariant").is_some_and(|v| {
                !choice(
                    v,
                    "original thumbnail reduced share share-alternate watermarked-original",
                )
            })
            || !d["required"].is_boolean()
            || !optional(d, "connectionId", 1, 200)
            || !optional(d, "targetId", 1, 200)
        {
            return Err(invalid("Invalid publication destination."));
        }
    }
    if let Some(t) = s.get("structure")
        && (!choice(
            &t["collectionType"],
            "collection gallery series playlist volume",
        ) || t["order"] != "intake"
            || !choice(&t["cover"], "first_eligible_image none"))
    {
        return Err(invalid("Choose supported content structure defaults."));
    }
    if let Some(c) = s.get("commerce") {
        commerce(c)?
    }
    if let Some(o) = s.get("commerceOffer")
        && (!string(&o["id"], 1, 200) || !choice(&o["environment"], "sandbox live"))
    {
        return Err(invalid("Choose a current offering version."));
    }
    if let Some(m) = s.get("metadata") {
        metadata(m)?
    }
    announcement(&s["announce"])?;
    if s.get("visibility")
        .is_some_and(|v| !choice(v, "public unlisted"))
    {
        return Err(invalid("Choose public or unlisted visibility."));
    }
    if !optional(s, "offerId", 1, 200) {
        return Err(invalid("Choose a valid offering."));
    }
    Ok(())
}
