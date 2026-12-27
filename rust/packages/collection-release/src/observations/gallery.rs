//! Reconcile an external gallery from retained account, publication and
//! placement evidence. Never infer a numeric public page from a folder UUID.
use super::*;
use percent_encoding::percent_decode_str;
use url::Url;

/// Resolve each record in the same connection before calling. A missing
/// assignment list means that only the original owner can use the grant.
pub struct Gallery<'a> {
    pub account: Option<&'a Value>,
    pub assignments: &'a [Value],
    pub collection: Option<&'a Value>,
    pub mapping: Option<&'a Value>,
    pub publication: Option<&'a Value>,
    pub remote: Option<&'a Value>,
}

fn numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn gallery_number(raw: &str, username: &str, id: &str) -> Option<String> {
    if raw.encode_utf16().count() > 1000 {
        return None;
    }
    let url = Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(
            url.host_str(),
            Some("www.deviantart.com" | "deviantart.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let parts: Vec<_> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if !(3..=4).contains(&parts.len())
        || parts[1] != "gallery"
        || !numeric(parts[2])
        || numeric(id) && parts[2] != id
        || percent_decode_str(parts[0])
            .decode_utf8()
            .ok()?
            .to_lowercase()
            != username.to_lowercase()
    {
        return None;
    }
    Some(parts[2].to_owned())
}

pub(super) fn link(account: &Value, gallery: &Value, id: &str) -> Option<String> {
    let username = account["externalUsername"].as_str()?;
    if username.is_empty()
        || username.len() > 1000
        || !username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let number = gallery["publicUrl"]
        .as_str()
        .and_then(|s| gallery_number(s, username, id))
        .or_else(|| numeric(id).then(|| id.to_owned()))?;
    Some(format!(
        "https://www.deviantart.com/{username}/gallery/{number}"
    ))
}

pub(crate) fn placed(row: &Value, id: &str) -> bool {
    let metadata = &row["rawMetadataJson"];
    let ids = row["externalCollectionIds"].as_array();
    // Older syncs stored folders inline. Never override explicit uncertainty
    // with a potentially stale list from the same snapshot.
    if row["syncStatus"] != "active"
        || metadata.get("galleryMembershipKnown").is_some()
        || ids.is_some_and(|v| !v.is_empty())
    {
        return metadata["galleryMembershipKnown"] == true
            && ids.is_some_and(|a| a.iter().any(|v| v == id));
    }
    let scalar = ["gallery_folder_id", "folderid"].map(|key| &metadata[key]);
    let lists = ["gallery_folders", "galleries"].map(|key| metadata[key].as_array());
    if !scalar.iter().any(|v| v.is_string()) && !lists.iter().any(Option::is_some) {
        return false;
    }
    scalar
        .into_iter()
        .chain(lists.into_iter().flatten().flatten())
        .any(|value| {
            if value["name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("featured"))
            {
                return false;
            }
            let candidate = if value.is_object() {
                ["folderid", "uuid", "id"]
                    .into_iter()
                    .map(|k| &value[k])
                    .find(|v| !v.is_null())
                    .and_then(Value::as_str)
            } else {
                value.as_str()
            };
            candidate.is_some_and(|s| s.trim() == id)
        })
}

fn audience(gallery: Option<&Value>) -> &str {
    match gallery.and_then(|g| g["accessType"].as_str()) {
        Some("public" | "regular") => "public",
        Some(
            "watchers_only" | "followers" | "watchers" | "followers_only" | "followers-only"
            | "watchers-only",
        ) => "followers",
        Some(other) => other,
        None => "unknown",
    }
}

impl Copy<'_> {
    pub fn gallery(&self, input: Gallery<'_>) -> Result<Value> {
        let r = self.expected;
        let target = &r["target"];
        if r["kind"] != "external_gallery"
            || target["provider"] != "deviantart"
            || !matches!(
                target["postType"].as_str(),
                Some("gallery" | "work-gallery")
            )
        {
            return Err(InvalidInput);
        }
        let connection = field(target, "connectionId")?;
        let placement = field(r, "placementId")?;
        if target["targetId"] != placement {
            return Err(InvalidInput);
        }
        let Gallery {
            account,
            assignments,
            collection,
            mapping,
            publication,
            remote,
        } = input;
        if let Some(p) = publication {
            self.publication(p)?;
        }
        for record in [account, collection, remote]
            .into_iter()
            .flatten()
            .chain(assignments.iter())
        {
            if record["externalAccountId"] != connection
                || record
                    .get("tenantId")
                    .is_some_and(|v| v != self.scope.tenant)
                || record
                    .get("platform")
                    .is_some_and(|v| *v != target["provider"])
            {
                return Err(InvalidInput);
            }
        }
        if let Some(row) = remote
            && row["externalPublicationId"] != r["publicationId"]
            && !publication.is_some_and(|p| {
                p["remoteId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && row["externalContentId"] == id)
            })
        {
            return Err(InvalidInput);
        }
        if mapping.is_some_and(|m| {
            m.get("tenantId").is_some_and(|v| v != self.scope.tenant)
                || m.get("creatorId").is_some_and(|v| v != self.scope.creator)
                || m["collectionId"] != self.scope.collection
                || m["remoteGalleryId"] != placement
                || m["accountId"] != connection
                || m["enabled"] != true
        }) || collection.is_some_and(|c| c["externalCollectionExternalId"] != placement)
        {
            return Err(InvalidInput);
        }
        let gallery = collection.filter(|g| {
            g["syncStatus"] != "missing"
                && g["availability"] != "removed"
                && g["deletedAt"].is_null()
        });
        let authorized = account.is_some_and(|a| {
            a["connectionStatus"] == "connected"
                && if assignments.is_empty() {
                    a["creatorIdentityId"] == self.scope.creator
                        || a["primaryCreatorIdentityId"] == self.scope.creator
                } else {
                    assignments
                        .iter()
                        .any(|b| b["creatorIdentityId"] == self.scope.creator)
                }
        });
        let state = if !authorized {
            "unsupported"
        } else if remote.is_some_and(|v| v["syncStatus"] == "error") {
            "failed"
        } else {
            "confirmed"
        };
        let mut row = self.base(state);
        let current = publication
            .map(|p| &p["sync"]["localRevision"])
            .filter(|v| !v.is_null())
            .or_else(|| {
                remote
                    .map(|v| &v["rawMetadataJson"]["workRevision"])
                    .filter(|v| !v.is_null())
            });
        if let Some(version) = current {
            row["contentRevision"] = json!(revision(version)?)
        }
        let work_gallery = target["postType"] == "work-gallery";
        if !work_gallery {
            row["collectionRevision"] = json!(
                mapping
                    .map(|m| revision(&m["generation"]))
                    .transpose()?
                    .unwrap_or_default()
            )
        }
        row["target"]["accountId"] = json!(
            account
                .map(|a| field(a, "externalUserId"))
                .transpose()?
                .unwrap_or("")
        );
        row["audience"] = json!(audience(gallery));
        let copy = remote
            .map(|v| field(v, "externalPublicationId"))
            .transpose()?
            .unwrap_or("undefined");
        let synced = remote.and_then(|v| v["lastSyncedAt"].as_str());
        let published = publication
            .and_then(|p| p["publishedAt"].as_str())
            .or(synced)
            .unwrap_or(self.now);
        let live = remote.is_some_and(|v| v["syncStatus"] == "active")
            && publication.is_some_and(|p| p["status"] == "live")
            && current.is_some();
        let available = (mapping.is_some() || work_gallery)
            && authorized
            && gallery.is_some()
            && (r["representationId"].is_null()
                || publication.is_some_and(|p| {
                    p["providerData"]["workflowRepresentationId"] == r["representationId"]
                }));
        row["evidence"] = json!({"kind":"external_gallery","reference":format!("external:{copy}:{}",synced.unwrap_or("")),
            "publishedAt":published,"publicationLive":live,"placementConfirmed":remote.is_some_and(|v|placed(v,placement)),
            "audienceAvailable":available});
        if let Some((a, g)) = account.zip(gallery) {
            optional_url(&mut row["evidence"], link(a, g, placement).as_deref());
        }
        Ok(row)
    }
}
