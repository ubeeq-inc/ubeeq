//! The version-one archive carries private working state. Never export send
//! authority, schedule bindings, destination accounts or storage descriptors.
use super::{
    Error, Result, Value, begin, identifier, invalid, json, list, revision, text, validation,
};

fn remove(v: &mut Value, keys: &[&str]) {
    if let Some(row) = v.as_object_mut() {
        for k in keys {
            row.remove(*k);
        }
    }
}

pub(super) fn settings(value: &mut Value) -> Result<()> {
    if !value.is_object() || !value["announce"].is_object() {
        return Err(Error::InvalidInput.into());
    }
    bounded_model(value)?;
    envelope(
        &value["announce"],
        &[
            "mode",
            "template",
            "destinationIds",
            "delayMs",
            "followUpDelayMs",
            "timing",
            "media",
            "mediaRequirement",
            "links",
            "latePolicy",
            "followUp",
        ],
    )?;
    remove(value, &["offerId", "commerceOffer", "releaseTime"]);
    if let Some(m) = value.get_mut("metadata") {
        m.get_mut("overrides")
            .and_then(Value::as_array_mut)
            .ok_or(Error::InvalidInput)?
            .retain(|row| {
                row["accountId"].as_str().is_none_or(str::is_empty)
                    && row["targetIds"].as_array().is_none_or(Vec::is_empty)
            });
    }
    for destination in value["publishDestinations"]
        .as_array_mut()
        .ok_or(Error::InvalidInput)?
    {
        envelope(
            destination,
            &[
                "destination",
                "connectionId",
                "targetId",
                "representation",
                "imageVariant",
                "required",
            ],
        )?;
        remove(destination, &["connectionId", "targetId"]);
    }
    let a = &mut value["announce"];
    a["destinationIds"] = json!([]);
    if a["mode"] != "off" {
        a["mode"] = json!("draft");
    }
    if let Some(template) = a.get_mut("template") {
        remove(
            template,
            &["destinationOverrides", "destinationCustomizations"],
        );
    }
    if a["timing"]["mode"] == "at_time" {
        a["timing"] = json!({"mode":"after_publication","timeZone":text(&a["timing"]["civilTime"]["timeZone"])?});
    }
    remove(a, &["followUp", "followUpDelayMs"]);
    Ok(())
}

// Reject unrecognised envelopes, embedded credentials and physical locators.
// Host validation still applies to templates, metadata and media.
fn envelope(v: &Value, allowed: &[&str]) -> Result<()> {
    if v.as_object()
        .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
    {
        Ok(())
    } else {
        Err(invalid("Invalid portable preparation."))
    }
}

fn reference(r: &Value, expected: Option<&str>) -> Result<()> {
    envelope(r, &["id", "kind", "revision"])?;
    identifier(text(&r["id"])?)?;
    revision(&r["revision"])?;
    if !matches!(r["kind"].as_str(), Some("work" | "collection"))
        || expected.is_some_and(|kind| r["kind"] != kind)
    {
        return Err(invalid("Invalid portable preparation."));
    }
    Ok(())
}

fn proposed(d: &Value) -> Result<()> {
    if let Some(changes) = d.get("changes") {
        envelope(
            changes,
            &[
                "id",
                "state",
                "target",
                "orderedIds",
                "additions",
                "replacements",
                "primaryId",
                "componentMetadata",
            ],
        )?;
        reference(&changes["target"], None)?;
        for name in ["orderedIds", "additions", "replacements"] {
            if list(&changes[name])?.len() > 250 {
                return Err(Error::InvalidInput.into());
            }
        }
    }
    if let Some(r) = d["entry"].get("target") {
        reference(r, None)?;
    }
    if let Some(preset) = d.get("preset") {
        envelope(preset, &["id", "revision", "name"])?;
        identifier(text(&preset["id"])?)?;
        revision(&preset["revision"])?;
    }
    if let Some(release) = d.get("releaseScope") {
        envelope(release, &["workIds", "componentIds"])?;
    }
    for target in list(&d["units"])? {
        reference(target, None)?;
    }
    for preview in list(&d["previews"])? {
        envelope(
            preview,
            &[
                "id",
                "target",
                "revision",
                "components",
                "offeringId",
                "representationIds",
                "previewCollectionId",
            ],
        )?;
        reference(&preview["target"], None)?;
        let parts = list(&preview["components"])?;
        if parts.len() > 250 {
            return Err(Error::InvalidInput.into());
        }
        for component in parts {
            envelope(
                component,
                &["intakeId", "assetId", "workId", "sourceRevision", "recipe"],
            )?;
            envelope(
                &component["recipe"],
                &[
                    "kind",
                    "regenerable",
                    "maxWidth",
                    "maxHeight",
                    "watermark",
                    "blur",
                    "start",
                    "end",
                    "startMs",
                    "endMs",
                ],
            )?;
        }
    }
    Ok(())
}

fn bounded_model(value: &Value) -> Result<()> {
    // Templates and authored bodies contain structured user data. Do not
    // accept an embedded transport capability in an extension field.
    let mut pending = vec![(value, 0)];
    while let Some((v, depth)) = pending.pop() {
        if depth > 64 {
            return Err(Error::InvalidInput.into());
        }
        if let Some(fields) = v.as_object() {
            for (key, child) in fields {
                if matches!(
                    key.as_str(),
                    "storageKey"
                        | "privateBucket"
                        | "bucketName"
                        | "objectKey"
                        | "uploadUrl"
                        | "downloadUrl"
                        | "signedUrl"
                        | "presignedUrl"
                        | "accessToken"
                        | "refreshToken"
                        | "credentials"
                ) {
                    return Err(invalid("Invalid portable preparation."));
                }
                pending.push((child, depth + 1));
            }
        } else if let Some(items) = v.as_array() {
            pending.extend(items.iter().map(|child| (child, depth + 1)));
        }
    }
    Ok(())
}

fn references(d: &Value) -> Result<()> {
    for name in ["units", "previews"] {
        if list(&d[name])?.len() > 250 {
            return Err(Error::InvalidInput.into());
        }
    }
    proposed(d)?;
    if let Some(h) = d.get("hierarchy") {
        envelope(h, &["children", "state"])?;
        if list(&h["children"])?.len() > 250
            || !matches!(h["state"].as_str(), Some("draft" | "applied"))
        {
            return Err(Error::InvalidInput.into());
        }
        for r in list(&h["children"])? {
            reference(r, Some("collection"))?;
        }
    }
    for object in list(&d["objects"])? {
        envelope(
            object,
            &[
                "id",
                "operationId",
                "filename",
                "media",
                "role",
                "state",
                "sourceFileId",
                "existingWork",
                "existingCollection",
                "result",
                "checksum",
                "targets",
                "provenance",
                "text",
                "body",
                "title",
                "error",
            ],
        )?;
        for (name, kind) in [
            ("existingWork", Some("work")),
            ("existingCollection", Some("collection")),
            ("result", None),
        ] {
            if let Some(r) = object.get(name) {
                reference(r, kind)?;
            }
        }
        if let Some(id) = object.get("sourceFileId") {
            identifier(text(id)?)?;
        }
    }
    Ok(())
}

pub(super) fn draft(mut d: Value, import: bool) -> Result<Value> {
    bounded_model(&d)?;
    if d["schemaVersion"] != 1
        || revision(&d["revision"])? == 0
        || import && (d["state"] != "draft" || !d["review"].is_null())
        // Early archives omit either editor field. Inserting defaults here
        // would change the fingerprint of an already accepted command.
        || d.get("arrangementConfirmed").is_some_and(|v| !v.is_boolean())
        || d.get("title").is_some_and(|v| !v.is_string())
    {
        return Err(invalid("Invalid portable preparation."));
    }
    identifier(text(&d["id"])?)?;
    text(&d["tenantId"])?;
    text(&d["creatorId"])?;
    envelope(
        &d,
        &[
            "id",
            "schemaVersion",
            "tenantId",
            "creatorId",
            "actorId",
            "revision",
            "createdAt",
            "updatedAt",
            "entry",
            "checkpoint",
            "state",
            "title",
            "arrangement",
            "arrangementConfirmed",
            "collectionType",
            "objects",
            "units",
            "settings",
            "preset",
            "changes",
            "hierarchy",
            "releaseScope",
            "previews",
            "review",
            "operationIds",
        ],
    )?;
    envelope(&d["entry"], &["intent", "target", "returnPath"])?;
    begin::check_entry(&d["entry"])?;
    references(&d)?;
    validation::draft(&d)?;
    envelope(
        &d["settings"],
        &[
            "metadata",
            "commerce",
            "commerceOffer",
            "structure",
            "access",
            "discovery",
            "preview",
            "previewWatermark",
            "previewMaxWidth",
            "visibility",
            "releaseTime",
            "offerId",
            "publishDestinations",
            "announce",
        ],
    )?;
    remove(&mut d, &["review"]);
    d["state"] = json!("draft");
    d["actorId"] = json!("restore-required");
    d["operationIds"] = json!([]);
    settings(&mut d["settings"])?;
    Ok(d)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follow_up_and_target_overrides_cannot_survive_import() {
        let mut value = json!({
            "metadata":{"overrides":[{"targetIds":["one"]},{"accountId":"two"},{"destination":"local"}]},
            "offerId":"hidden","commerceOffer":{"id":"a"},"releaseTime":{"instant":"now"},
            "publishDestinations":[{"destination":"share","connectionId":"old","targetId":"before"}],
            "announce":{"mode":"after_publication","timing":{"mode":"at_time","civilTime":{"timeZone":"UTC"}},
                "destinationIds":["web"],"followUpDelayMs":600000,"followUp":{"destinationIds":["also"]},
                "template":{"destinationCustomizations":{"secret":{}},"destinationOverrides":{"web":{}}}}
        });
        settings(&mut value).unwrap();
        assert_eq!(
            value,
            json!({"metadata":{"overrides":[{"destination":"local"}]},
            "publishDestinations":[{"destination":"share"}],
            "announce":{"mode":"draft","timing":{"mode":"after_publication","timeZone":"UTC"},"destinationIds":[],"template":{}}})
        );
        let first = value.clone();
        settings(&mut value).unwrap();
        assert_eq!(value, first);
    }
    #[test]
    fn malformed_nested_copies_do_not_create_implicit_objects() {
        for value in [
            json!(true),
            json!("x"),
            json!([]),
            json!({"announce":1}),
            json!({"announce":{},"metadata":false}),
            json!({"announce":{},"publishDestinations":["x"]}),
        ] {
            assert!(settings(&mut value.clone()).is_err());
        }
        assert!(bounded_model(&json!({"a":[{"b":{"uploadUrl":"capability"}}]})).is_err());
        assert!(reference(&json!({"id":"id","kind":"unknown","revision":1}), None).is_err());
        assert!(
            reference(
                &json!({"id":"id","kind":"work","revision":1}),
                Some("collection")
            )
            .is_err()
        );
    }
}
