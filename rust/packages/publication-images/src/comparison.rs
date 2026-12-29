use crate::{Error, fingerprint, is_identifier, safe_integer, variant};
use serde_json::{Value, json};
use ubeeq_ecmascript_date::{Utc, parse_json};

pub(crate) fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn image_mime(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| s.strip_prefix("image/"))
        .is_some_and(|subtype| {
            !subtype.is_empty()
                && subtype.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')
                })
        })
}

fn dimensions_and_mime(value: &Value) -> bool {
    ["sizeBytes", "width", "height"]
        .iter()
        .all(|k| safe_integer(&value[*k]).is_some_and(|n| n > 0))
        && image_mime(&value["mimeType"])
}

fn valid_binding(snapshot: &Value) -> bool {
    let Some(binding) = snapshot.get("remoteBinding") else {
        return snapshot.get("remoteTransition").is_none();
    };
    if ![
        "providerNamespace",
        "objectType",
        "ownershipBoundary",
        "remoteId",
    ]
    .iter()
    .all(|key| is_identifier(&binding[*key]))
        || binding["providerNamespace"] != snapshot["account"]["providerNamespace"]
        || binding["remoteId"]
            .as_str()
            .is_some_and(|id| id.starts_with("pending:"))
    {
        return false;
    }
    snapshot.get("remoteTransition").is_none_or(|transition| {
        transition["kind"] == "publish-draft"
            && snapshot["desiredStatus"] == "live"
            && is_identifier(&transition["resultObjectType"])
            && transition["resultObjectType"] != binding["objectType"]
    })
}

/// Check the structure of a private, server-created image review. The host
/// still verifies the file, permissions, target access and remote identity.
/// Neither the review nor its file reference belongs in a public projection.
pub fn validate_review(value: &Value) -> Result<(), Error> {
    let account = &value["account"];
    let source = &value["source"];
    let file = &value["file"];
    if safe_integer(&value["schemaVersion"]) != Some(1)
        || ![
            &value["publicationId"],
            &value["workId"],
            &value["connectionId"],
            &account["providerNamespace"],
            &account["remoteAccountId"],
            &source["assetId"],
            &file["fileReference"],
        ]
        .into_iter()
        .all(is_identifier)
        || safe_integer(&value["configurationRevision"]).is_none()
        || safe_integer(&value["workRevision"]).is_none_or(|n| n == 0)
        || ![
            &source["checksum"],
            &file["checksum"],
            &value["metadataFingerprint"],
            &value["dependencyFingerprint"],
            &value["imageFingerprint"],
            &value["recipeFingerprint"],
        ]
        .into_iter()
        .all(digest)
        || value
            .get("watermarkFingerprint")
            .is_some_and(|v| !digest(v))
        || !dimensions_and_mime(file)
        || !variant(&value["variant"])
        || !matches!(value["imageChoice"].as_str(), Some("saved" | "operation"))
        || value.get("collectionId").is_some_and(|v| !is_identifier(v))
        || !valid_binding(value)
        || !matches!(
            value["desiredStatus"].as_str(),
            Some("draft" | "live" | "scheduled")
        )
        || !value["metadata"].is_object()
    {
        return Err(Error::InvalidReview);
    }
    let targets = value["targets"].as_array().ok_or(Error::InvalidReview)?;
    let mut seen = std::collections::HashSet::new();
    if targets.len() > 100
        || targets.iter().any(|target| {
            !is_identifier(&target["id"])
                || !is_identifier(&target["access"])
                || !seen.insert(target["id"].as_str())
        })
    {
        return Err(Error::InvalidReview);
    }
    crate::canonical_json(value)?;
    Ok(())
}

/// Validate the public delivery fields before accepting confirmed evidence.
/// A host must store only public evidence here, never private storage details.
pub fn validate_delivery(value: &Value) -> Result<(), Error> {
    if !is_identifier(&value["operationId"])
        || !is_identifier(&value["sourceAssetId"])
        || !matches!(parse_json(value.get("confirmedAt"),&Utc),Ok(Some(n)) if n.is_finite())
        || ![
            "imageFingerprint",
            "sourceChecksum",
            "fileChecksum",
            "recipeFingerprint",
        ]
        .iter()
        .all(|key| digest(&value[*key]))
        || value
            .get("watermarkFingerprint")
            .is_some_and(|f| !digest(f))
        || !dimensions_and_mime(value)
        || !variant(&value["variant"])
    {
        return Err(Error::InvalidEvidence);
    }
    Ok(())
}

/// Compare the desired image to previously verified evidence. This calculation
/// does not validate a receipt or authorize any action. Call `validate_delivery`
/// before admitting a receipt to storage.
pub fn compare(input: &Value) -> Result<Value, Error> {
    let resolution = &input["resolution"];
    let blocked = !resolution["blockers"]
        .as_array()
        .ok_or(Error::InvalidSelection)?
        .is_empty();
    let before = input.get("confirmed").filter(|v| !v.is_null());
    let mut reasons = Vec::new();
    if blocked {
        reasons.push("unavailable_configuration");
    }
    if let Some(row) = before {
        if !row.is_object() {
            return Err(Error::InvalidEvidence);
        }
        if row.get("sourceAssetId") != input.get("sourceAssetId")
            || row.get("sourceChecksum") != input.get("sourceChecksum")
        {
            reasons.push("source_changed");
        }
        if row.get("variant") != resolution.get("variant") {
            reasons.push("variant_changed");
        }
        if row.get("recipeFingerprint") != input.get("recipeFingerprint")
            || resolution.get("dimensions").is_some_and(|d| {
                !d.is_null()
                    && (row["width"].as_f64() != d["width"].as_f64()
                        || row["height"].as_f64() != d["height"].as_f64())
            })
        {
            reasons.push("recipe_changed");
        }
        if row.get("watermarkFingerprint") != input.get("watermarkFingerprint") {
            reasons.push("watermark_changed");
        }
    } else {
        reasons.push("unknown_delivery");
    }
    let mut binding = json!({});
    for (source, target) in [
        ("publicationId", "publicationId"),
        ("imageFingerprint", "desired"),
    ] {
        if let Some(value) = resolution.get(source) {
            binding[target] = value.clone();
        }
    }
    for key in [
        "sourceAssetId",
        "sourceChecksum",
        "recipeFingerprint",
        "watermarkFingerprint",
        "confirmed",
    ] {
        if let Some(value) = input.get(key) {
            binding[key] = value.clone();
        }
    }
    let fingerprint = fingerprint(&binding)?;
    let accepted = !reasons.is_empty()
        && !blocked
        && before.is_some()
        && input["acceptedDifferenceFingerprint"] == fingerprint;
    Ok(json!({"reasons":reasons,"fingerprint":fingerprint,"accepted":accepted}))
}
