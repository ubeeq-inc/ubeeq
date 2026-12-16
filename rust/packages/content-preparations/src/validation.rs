//! Shared persisted-field limits. Hosts additionally validate their template,
//! timing, visibility and media bindings through View::validate.
use super::*;

fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(InvalidInput) }
}
fn string(v: &Value, min: usize, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| (min..=max).contains(&s.encode_utf16().count()))
}
fn optional(v: &Value, name: &str, min: usize, max: usize) -> bool {
    v.get(name).is_none_or(|s| string(s, min, max))
}
fn choice(v: &Value, set: &[&str]) -> bool {
    v.as_str().is_some_and(|s| set.contains(&s))
}
fn strings(v: &Value, max: usize, min_len: usize, max_len: usize) -> bool {
    v.as_array()
        .is_some_and(|a| a.len() <= max && a.iter().all(|s| string(s, min_len, max_len)))
}
pub(super) fn body(v: &Value) -> Result<()> {
    let mut stack = vec![(v, 1)];
    let mut visited = 0;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        check(visited <= 10000)?;
        if let Some(items) = node.as_array() {
            check(depth <= 64 && items.len() <= 10000 - visited - stack.len())?;
            stack.extend(items.iter().map(|v| (v, depth + 1)));
        } else if let Some(items) = node.as_object() {
            check(depth <= 64 && items.len() <= 10000 - visited - stack.len())?;
            stack.extend(items.values().map(|v| (v, depth + 1)));
        }
    }
    Ok(())
}

pub(super) fn intake(items: &[Value]) -> Result<()> {
    check(items.len() <= 250)?;
    let mut ids = HashSet::new();
    for item in items {
        check(
            string(&item["id"], 1, 200)
                && ids.insert(text(&item["id"])?)
                && string(&item["operationId"], 1, 200)
                && string(&item["filename"], 0, 255)
                && choice(
                    &item["media"],
                    &[
                        "image",
                        "gallery",
                        "video",
                        "audio",
                        "literature",
                        "article",
                        "animation",
                        "mixed",
                    ],
                )
                && choice(
                    &item["role"],
                    &["original", "preview", "cover", "attachment", "excluded"],
                )
                && choice(
                    &item["state"],
                    &["pending", "processing", "ready", "failed", "reference"],
                )
                && choice(
                    &item["provenance"],
                    &[
                        "uploaded_original",
                        "uploaded_prepared",
                        "existing",
                        "authored",
                        "external_reference",
                    ],
                )
                && strings(&item["targets"], 250, 1, 200)
                && optional(item, "title", 0, 300)
                && optional(item, "text", 0, 100000),
        )?;
        if !item["existingCollection"].is_null() {
            check(
                item["existingCollection"]["kind"] == "collection"
                    && item["provenance"] == "existing"
                    && choice(&item["role"], &["original", "excluded"]),
            )?;
        }
        if item["role"] == "preview" {
            for target in list(&item["targets"])? {
                check(
                    !items
                        .iter()
                        .any(|o| o["id"] == *target && o["role"] != "original"),
                )?;
            }
        }
        if let Some(blocks) = item.get("body") {
            body(blocks)?;
        }
    }
    Ok(())
}

fn defaults(v: &Value) -> Result<()> {
    for (key, value) in v.as_object().ok_or(InvalidInput)? {
        check(match key.as_str() {
            "tags" | "matureClassification" => strings(value, 100, 0, 100),
            "matureLevel" => choice(value, &["moderate", "strict"]),
            "displayResolution" => {
                value.is_null()
                    || matches!(
                        value.as_u64(),
                        Some(400 | 600 | 800 | 900 | 1024 | 1280 | 1600 | 1920)
                    )
            }
            "isMature" | "isAiGenerated" | "noAi" | "allowFreeDownload" | "addWatermark"
            | "allowComments" => value.is_boolean(),
            _ => false,
        })?;
    }
    Ok(())
}
fn metadata(v: &Value) -> Result<()> {
    for field in ["titlePattern", "descriptionPattern"] {
        if let Some(s) = v.get(field) {
            check(string(s, 0, 10000))?;
            let pattern = s.as_str().ok_or(InvalidInput)?;
            for (i, _) in pattern.match_indices('{') {
                if let Some((token, _)) = pattern[i + 1..].split_once('}') {
                    check(matches!(token, "title" | "description" | "creator"))?;
                }
            }
        }
    }
    defaults(&v["shared"])?;
    let overrides = list(&v["overrides"])?;
    check(overrides.len() <= 100)?;
    for o in overrides {
        check(
            string(&o["destination"], 0, 100)
                && optional(o, "accountId", 0, 200)
                && o.get("targetIds").is_none_or(|a| strings(a, 100, 1, 200)),
        )?;
        defaults(&o["values"])?;
    }
    Ok(())
}

fn commerce(v: &Value) -> Result<()> {
    let amount = text(&v["amount"])?;
    let (whole, fraction) = amount
        .split_once('.')
        .map_or((amount, None), |(w, f)| (w, Some(f)));
    check(
        (1..=10).contains(&whole.len())
            && whole.bytes().all(|b| b.is_ascii_digit())
            && fraction.is_none_or(|f| {
                (1..=2).contains(&f.len())
                    && f.bytes().all(|b| b.is_ascii_digit())
                    && v["currency"] != "JPY"
            })
            && amount.bytes().any(|b| matches!(b, b'1'..=b'9'))
            && choice(&v["currency"], &["USD", "CAD", "EUR", "GBP", "AUD", "JPY"])
            && (v["kind"] == "purchase"
                || v["kind"] == "subscription" && choice(&v["billing"], &["month", "year"]))
            && string(&v["terms"], 0, 10000)
            && string(&v["supportEmail"], 0, 254)
            && v["downloads"].is_boolean()
            && v["packageDownload"].is_boolean()
            && v["futureAdditions"] == "included"
            && optional(v, "planName", 0, 127),
    )
}

fn announce(v: &Value) -> Result<()> {
    check(
        choice(&v["mode"], &["off", "draft", "after_publication"])
            && strings(&v["destinationIds"], 20, 1, 200)
            && revision(&v["delayMs"])? <= 31_536_000_000,
    )?;
    let ids = list(&v["destinationIds"])?;
    check(ids.iter().collect::<HashSet<_>>().len() == ids.len())?;
    if let Some(f) = v.get("followUpDelayMs") {
        check((600000..=31_536_000_000).contains(&revision(f)?))?;
    }
    if !v["followUp"].is_null() {
        check(strings(
            &v["followUp"]["destinationIds"],
            usize::MAX,
            1,
            200,
        ))?;
    }
    for trigger in [v, &v["followUp"]] {
        check(
            trigger
                .get("mediaRequirement")
                .is_none_or(|r| r == "select_managed_previews"),
        )?;
    }
    Ok(())
}

pub(super) fn draft(d: &Value) -> Result<()> {
    intake(list(&d["objects"])?)?;
    let settings = &d["settings"];
    check(
        choice(
            &settings["access"],
            &["private", "free", "premium", "members"],
        ) && settings["discovery"].is_boolean()
            && settings["previewWatermark"].is_boolean()
            && choice(&settings["preview"], &["none", "uploaded", "generated"])
            && (64..=10000).contains(&revision(&settings["previewMaxWidth"])?)
            && settings
                .get("visibility")
                .is_none_or(|s| choice(s, &["public", "unlisted"]))
            && optional(settings, "offerId", 1, 200),
    )?;
    let destinations = list(&settings["publishDestinations"])?;
    check(destinations.len() <= 20)?;
    for dest in destinations {
        check(
            string(&dest["destination"], 1, 100)
                && choice(&dest["representation"], &["full", "preview", "link"])
                && dest["required"].is_boolean()
                && optional(dest, "connectionId", 1, 200)
                && optional(dest, "targetId", 1, 200)
                && dest.get("imageVariant").is_none_or(|v| {
                    choice(
                        v,
                        &[
                            "original",
                            "thumbnail",
                            "reduced",
                            "share",
                            "share-alternate",
                            "watermarked-original",
                        ],
                    )
                }),
        )?;
    }
    if !settings["structure"].is_null() {
        let s = &settings["structure"];
        check(
            choice(
                &s["collectionType"],
                &["collection", "gallery", "series", "playlist", "volume"],
            ) && s["order"] == "intake"
                && choice(&s["cover"], &["first_eligible_image", "none"]),
        )?;
    }
    if !settings["commerce"].is_null() {
        commerce(&settings["commerce"])?;
    }
    if !settings["commerceOffer"].is_null() {
        let offer = &settings["commerceOffer"];
        check(string(&offer["id"], 1, 200) && choice(&offer["environment"], &["sandbox", "live"]))?;
    }
    if !settings["metadata"].is_null() {
        metadata(&settings["metadata"])?;
    }
    announce(&settings["announce"])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amount_and_currency_limits_are_checked_as_decimal_text() {
        let mut c = json!({"kind":"purchase","amount":"0.01","currency":"USD","terms":"","supportEmail":"",
            "downloads":false,"packageDownload":false,"futureAdditions":"included"});
        assert!(commerce(&c).is_ok());
        c["currency"] = json!("JPY");
        assert!(commerce(&c).is_err());
        for invalid in ["0", "1.0", "1e2", "+1", "12345678901", "-1", "０"] {
            c["amount"] = json!(invalid);
            assert!(commerce(&c).is_err());
        }
        c["amount"] = json!("1");
        assert!(commerce(&c).is_ok());
    }
    #[test]
    fn checks_utf16_and_stored_block_limits() {
        assert!(!string(&json!("🌿"), 0, 1));
        assert!(string(&json!("🌿"), 0, 2));
        let mut value = json!([]);
        for _ in 0..63 {
            value = json!([value])
        }
        assert!(body(&value).is_ok());
        assert!(body(&json!([value])).is_err());
        assert!(body(&json!(vec![0; 9999])).is_ok());
        assert!(body(&json!(vec![0; 10000])).is_err());
    }
    #[test]
    fn metadata_only_admits_bounded_known_defaults() {
        let mut v =
            json!({"shared":{"tags":["a"]},"overrides":[],"titlePattern":"{title} by {creator}"});
        assert!(metadata(&v).is_ok());
        v["shared"]["access"] = json!("public");
        assert!(metadata(&v).is_err());
        v["shared"] = json!({});
        v["titlePattern"] = json!("{unknown}");
        assert!(metadata(&v).is_err());
    }
}
