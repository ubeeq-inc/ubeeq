use super::{InvalidRecord, Result, array, authored, copy_into, fields, strings};
use serde_json::{Value, json};

fn metadata(value: &Value) -> Result<Value> {
    let mut m = fields(value, "titlePattern descriptionPattern")?;
    m["shared"] = values(&value["shared"])?;
    m["overrides"] = array(&value["overrides"], |row| {
        let mut result = fields(row, "destination accountId")?;
        copy_into(row, &mut result, "targetIds", strings)?;
        result["values"] = values(&row["values"])?;
        Ok(result)
    })?;
    Ok(m)
}
fn values(value: &Value) -> Result<Value> {
    let mut v = fields(
        value,
        "isMature matureLevel isAiGenerated noAi displayResolution allowFreeDownload addWatermark allowComments",
    )?;
    for list in ["tags", "matureClassification"] {
        copy_into(value, &mut v, list, strings)?;
    }
    Ok(v)
}
fn template(value: &Value) -> Result<Value> {
    let mut out = json!({});
    if !value["blocks"].is_array() {
        return Err(InvalidRecord);
    }
    for key in [
        "blocks",
        "fields",
        "presentation",
        "platformCustomizations",
        "destinationCustomizations",
        "destinationOverrides",
    ] {
        copy_into(value, &mut out, key, authored)?;
    }
    Ok(out)
}
fn timing(value: &Value) -> Result<Value> {
    let mut out = fields(value, "mode durationMs timeZone")?;
    copy_into(value, &mut out, "anchor", |v| {
        fields(v, "mode destinationKey")
    })?;
    copy_into(value, &mut out, "civilTime", |v| {
        fields(v, "timeZone localDateTime offsetMinutes instant")
    })?;
    Ok(out)
}
fn message(value: &Value) -> Result<Value> {
    let mut m = fields(value, "mediaRequirement")?;
    m["destinationIds"] = strings(&value["destinationIds"])?;
    copy_into(value, &mut m, "media", |v| {
        let mut media = fields(v, "mode altText caption")?;
        copy_into(v, &mut media, "assets", |a| {
            array(a, |r| fields(r, "assetId altText caption"))
        })?;
        Ok(media)
    })?;
    copy_into(value, &mut m, "latePolicy", |v| {
        fields(v, "mode maximumLatenessMs")
    })?;
    copy_into(value, &mut m, "timing", timing)?;
    copy_into(value, &mut m, "template", template)?;
    Ok(m)
}
fn announce(value: &Value) -> Result<Value> {
    let mut out = message(value)?;
    let params = fields(value, "mode delayMs followUpDelayMs")?;
    for (key, v) in params.as_object().ok_or(InvalidRecord)? {
        out[key] = v.clone()
    }
    copy_into(value, &mut out, "links", |v| {
        let mut links = json!({});
        let link = |r: &Value| fields(r, "destinationKey label");
        copy_into(v, &mut links, "primary", link)?;
        links["secondary"] = array(&v["secondary"], link)?;
        Ok(links)
    })?;
    copy_into(value, &mut out, "followUp", message)?;
    Ok(out)
}
pub(super) fn project(source: &Value, reusable: bool) -> Result<Value> {
    let mut out = fields(
        source,
        "access discovery preview previewWatermark previewMaxWidth visibility",
    )?;
    copy_into(source, &mut out, "structure", |v| {
        fields(v, "collectionType order cover")
    })?;
    copy_into(source, &mut out, "metadata", metadata)?;
    copy_into(source, &mut out, "commerce", |v| {
        fields(
            v,
            "kind amount currency terms supportEmail downloads packageDownload futureAdditions billing planName",
        )
    })?;
    if !reusable {
        copy_into(source, &mut out, "offerId", |v| {
            v.as_str().map(Value::from).ok_or(InvalidRecord)
        })?;
        copy_into(source, &mut out, "releaseTime", |v| {
            fields(v, "instant localDateTime timeZone offsetMinutes")
        })?;
        copy_into(source, &mut out, "commerceOffer", |v| {
            fields(v, "id environment")
        })?;
    }
    out["publishDestinations"] = array(&source["publishDestinations"], |d| {
        fields(
            d,
            "destination connectionId targetId representation imageVariant required",
        )
    })?;
    out["announce"] = announce(&source["announce"])?;
    Ok(out)
}
