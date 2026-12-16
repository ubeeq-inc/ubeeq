//! Project only reusable choices into a saved setup. Never copy an absolute
//! release schedule, existing offer, approved remote identity or media grant.
use super::{Error, Result, Value, invalid, json, list, text};

pub(super) fn select(row: &Value, fields: &[&str]) -> Value {
    let mut result = json!({});
    for &name in fields {
        if let Some(field) = row.get(name) {
            result[name] = field.clone();
        }
    }
    result
}
fn span(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        let s = s.to_ascii_lowercase();
        s.contains("http://") || s.contains("https://")
    })
}

fn link(link: &Value) -> Result<Value> {
    let mut row = select(
        link,
        &[
            "id",
            "label",
            "appearance",
            "required",
            "showCount",
            "countUnit",
        ],
    );
    let source = &link["source"];
    row["source"] = match source["kind"].as_str() {
        Some("publication") if source["collectionId"].is_null() => {
            select(source, &["kind", "destinationKey"])
        }
        Some("primary") => json!({"kind":"primary"}),
        _ => {
            return Err(invalid(
                "Use links to the current subject instead of specific URLs or Collections in this preset.",
            ));
        }
    };
    Ok(row)
}
fn map(value: &Value, project: fn(&Value) -> Result<Value>) -> Result<Value> {
    let rows = list(value)?
        .iter()
        .map(project)
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(rows))
}

fn block(value: &Value) -> Result<Value> {
    if ["assetId", "fileId", "url", "html", "data"]
        .iter()
        .any(|&name| !value[name].is_null())
        || value["children"]
            .as_array()
            .is_some_and(|children| !children.is_empty())
    {
        return Err(invalid(
            "Replace content-specific media, links and embedded content with reusable subject variables before saving this preset.",
        ));
    }
    if ["text", "quote", "caption", "title"]
        .iter()
        .any(|&name| span(&value[name]))
    {
        return Err(invalid(
            "Use a subject link variable instead of a specific URL in this preset.",
        ));
    }
    let mut output = select(
        value,
        &[
            "id",
            "type",
            "text",
            "level",
            "caption",
            "quote",
            "author",
            "title",
            "label",
            "alt",
            "question",
            "items",
            "answers",
            "groupId",
            "linkAppearance",
        ],
    );
    if let Some(group) = value.get("linkGroup") {
        let mut links = select(group, &["heading"]);
        links["links"] = map(&group["links"], link)?;
        output["linkGroup"] = links;
    }
    Ok(output)
}
fn presentation(input: &Value, out: &mut Value) {
    if let Some(present) = input.get("presentation") {
        out["presentation"] = select(present, &["discord", "title"]);
    }
}

fn template(t: &Value) -> Result<Value> {
    let mut out = json!({"blocks":map(&t["blocks"],block)?});
    if let Some(fields) = t.get("fields") {
        if span(&fields["seriesName"]) || span(&fields["eventLabel"]) {
            return Err(invalid(
                "Use reusable branding or event labels instead of concrete URLs in preset fields.",
            ));
        }
        out["fields"] = select(fields, &["seriesName", "eventLabel"]);
    }
    presentation(t, &mut out);
    for key in ["platformCustomizations", "destinationCustomizations"] {
        if let Some(custom) = t.get(key) {
            let mut rows = json!({});
            for (name, spec) in custom.as_object().ok_or(Error::InvalidInput)? {
                let mut row = select(spec, &["order"]);
                presentation(spec, &mut row);
                if let Some(overrides) = spec.get("blockOverrides") {
                    let mut blocks = json!({});
                    for (id, item) in overrides.as_object().ok_or(Error::InvalidInput)? {
                        blocks[id] = if item.is_null() {
                            Value::Null
                        } else {
                            block(item)?
                        };
                    }
                    row["blockOverrides"] = blocks;
                }
                rows[name] = row;
            }
            out[key] = rows;
        }
    }
    if let Some(custom) = t.get("destinationOverrides") {
        let mut rows = json!({});
        for (name, items) in custom.as_object().ok_or(Error::InvalidInput)? {
            rows[name] = map(items, block)?;
        }
        out["destinationOverrides"] = rows;
    }
    Ok(out)
}

fn channel(value: &Value) -> Result<Value> {
    let mut out = select(value, &["destinationIds", "mediaRequirement"]);
    if let Some(choice) = value.get("media") {
        out["media"] = if choice["mode"] == "cover" {
            select(choice, &["mode", "caption", "altText"])
        } else {
            json!({"mode":"none"})
        };
        if choice["mode"] == "managed_previews" {
            out["mediaRequirement"] = json!("select_managed_previews");
        }
    }
    if let Some(t) = value.get("template") {
        out["template"] = template(t)?;
    }
    if let Some(p) = value.get("latePolicy") {
        out["latePolicy"] = select(p, &["mode", "maximumLatenessMs"]);
    }
    Ok(out)
}

fn zone(t: &Value) -> Result<&str> {
    Ok(text(if t["mode"] == "at_time" {
        &t["civilTime"]["timeZone"]
    } else {
        &t["timeZone"]
    })?)
}
fn announce(a: &Value) -> Result<Value> {
    let mut out = channel(a)?;
    for name in ["mode", "delayMs", "followUpDelayMs"] {
        if let Some(v) = a.get(name) {
            out[name] = v.clone();
        }
    }
    if let Some(t) = a.get("timing") {
        out["timing"] = if t["mode"] == "delay_after_publication" {
            select(t, &["mode", "timeZone", "durationMs"])
        } else {
            json!({"mode":"after_publication","timeZone":zone(t)?})
        };
    }
    if let Some(links) = a.get("links") {
        let mut defaults = json!({});
        if let Some(primary) = links.get("primary") {
            defaults["primary"] = select(primary, &["destinationKey", "label"]);
        }
        defaults["secondary"] = map(&links["secondary"], |l| {
            Ok(select(l, &["destinationKey", "label"]))
        })?;
        out["links"] = defaults;
    }
    if let Some(follow) = a.get("followUp") {
        let mut child = channel(follow)?;
        let t = &follow["timing"];
        let delay = if t["mode"] == "at_time" {
            a.get("followUpDelayMs").cloned().unwrap_or(json!(86400000))
        } else {
            t["durationMs"].clone()
        };
        let anchor = &t["anchor"];
        let parent = if anchor["mode"] == "parent_destination" {
            select(anchor, &["mode", "destinationKey"])
        } else {
            select(anchor, &["mode"])
        };
        child["timing"] = json!({"mode":"delay_after_parent","durationMs":delay,"timeZone":zone(t)?,"anchor":parent});
        out["followUp"] = child;
    }
    Ok(out)
}

pub(super) fn reusable(s: &Value) -> Result<Value> {
    let mut out = select(
        s,
        &[
            "access",
            "discovery",
            "preview",
            "previewWatermark",
            "previewMaxWidth",
            "visibility",
        ],
    );
    if let Some(row) = s.get("metadata") {
        let mut metadata = select(row, &["titlePattern", "descriptionPattern", "shared"]);
        metadata["overrides"] = map(&row["overrides"], |v| {
            Ok(select(
                v,
                &["destination", "accountId", "targetIds", "values"],
            ))
        })?;
        out["metadata"] = metadata;
    }
    if let Some(c) = s.get("commerce") {
        out["commerce"] = select(
            c,
            &[
                "kind",
                "amount",
                "currency",
                "terms",
                "supportEmail",
                "downloads",
                "packageDownload",
                "futureAdditions",
                "billing",
                "planName",
            ],
        );
    }
    if let Some(group) = s.get("structure") {
        out["structure"] = select(group, &["collectionType", "order", "cover"]);
    }
    out["publishDestinations"] = map(&s["publishDestinations"], |d| {
        Ok(select(
            d,
            &[
                "destination",
                "connectionId",
                "targetId",
                "representation",
                "imageVariant",
                "required",
            ],
        ))
    })?;
    out["announce"] = announce(&s["announce"])?;
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_carry_media_links_or_publication_stamps_across_subjects() {
        let row = json!({"access":"private","offerId":"live","commerceOffer":{"id":"once"},"releaseTime":"fixed",
            "publishDestinations":[{"destination":"studio","approved":true}],"metadata":{"shared":{},
                "overrides":[{"values":{},"destination":"local","publicationId":"published","targetIds":["album"]}]},
            "announce":{"mode":"draft","destinationIds":["home"],"delayMs":0,"authorization":"one-time",
                "timing":{"mode":"at_time","civilTime":{"timeZone":"Etc/UTC","date":"2099-01-01"}},
                "media":{"mode":"managed_previews","assets":[{"id":"only-this-work"}]},
                "followUp":{"destinationIds":["home"],"media":{"mode":"cover","caption":"Cover","assetId":"once"},
                    "timing":{"mode":"at_time","civilTime":{"timeZone":"Etc/UTC"},"anchor":{"mode":"corresponding_destination"}}}}});
        let value = reusable(&row).unwrap();
        assert_eq!(
            value,
            json!({"access":"private","publishDestinations":[{"destination":"studio"}],
            "metadata":{"shared":{},"overrides":[{"values":{},"destination":"local","targetIds":["album"]}]},
            "announce":{"mode":"draft","destinationIds":["home"],"delayMs":0,
                "timing":{"mode":"after_publication","timeZone":"Etc/UTC"},
                "media":{"mode":"none"},"mediaRequirement":"select_managed_previews",
                "followUp":{"destinationIds":["home"],"media":{"mode":"cover","caption":"Cover"},
                   "timing":{"mode":"delay_after_parent","timeZone":"Etc/UTC","durationMs":86400000,"anchor":{"mode":"corresponding_destination"}}}}})
        );
    }

    #[test]
    fn links_and_overrides_are_checked_before_becoming_defaults() {
        let mut t = json!({"blocks":[{"type":"paragraph","id":"copy","text":"{title}"}]});
        let special = json!({"type":"paragraph","id":"copy","text":"https://invalid.example/"});
        for (key, value) in [
            ("fields", json!({"seriesName":"HTTP://invalid.example"})),
            ("destinationOverrides", json!({"local":[special]})),
            (
                "platformCustomizations",
                json!({"local":{"blockOverrides":{"copy":special}}}),
            ),
            (
                "destinationCustomizations",
                json!({"local":{"blockOverrides":{"copy":{"fileId":"original"}}}}),
            ),
        ] {
            t[key] = value;
            assert!(template(&t).is_err());
            t.as_object_mut().unwrap().remove(key);
        }
        assert!(template(&t).is_ok());
        assert!(block(&json!({"linkGroup":{"links":[{"source":{"kind":"publication","collectionId":"specific"}}]}})).is_err());
    }
}
