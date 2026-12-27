//! Derive stable local identifiers and proposed records. A host must guard
//! every existing item and conditionally create absent records. The asset
//! proposal is insert-only. None of these records authorize a transfer.
use super::*;
use crate::metadata;
use sha2::{Digest, Sha256};

pub struct DraftRequest<'a> {
    pub work: &'a Value,
    pub account: &'a Value,
    pub gallery: &'a str,
    pub preview: bool,
    /// The explicit local publication target, independent of the current
    /// visibility and of any later confirmed dispatch.
    pub target: Desired,
    pub now: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Draft {
    pub publication_id: String,
    pub created: bool,
    pub remote: Option<Value>,
    pub publication: Option<Value>,
    pub intents: Vec<Value>,
    pub asset_if_absent: Value,
}

fn stable_id(scope: Scope<'_>, subject: &str, gallery: &str) -> String {
    let identity = json!([scope.tenant, scope.work, subject, gallery]);
    format!("da-gallery-{:x}", Sha256::digest(identity.to_string()))
}

fn target(status: Desired) -> &'static str {
    match status {
        Desired::Live => "published",
        Desired::Draft => "draft",
    }
}

fn source_copy(
    input: &DraftRequest<'_>,
    scope: Scope<'_>,
    id: &str,
    gallery: &Value,
    content: &metadata::Metadata,
) -> Result<Value> {
    let preset = &input.account["deviantArtPublishingPreset"];
    if !preset.is_null() && !preset.is_object() {
        return Err(Error::InvalidRecord);
    }
    let mut data = json!({"galleryCopyLabel":gallery["name"],"galleryCopyPreview":input.preview,
        "galleryCopyAccess":gallery["accessType"],"feature":gallery["accessType"]=="regular"});
    for (name, local) in [
        ("allowFreeDownload", "allow_free_download"),
        ("addWatermark", "add_watermark"),
        ("isMature", "is_mature"),
        ("isAiGenerated", "is_ai_generated"),
        ("noAi", "noai"),
    ] {
        data[local] = if preset[name].is_null() {
            json!(false)
        } else {
            json!(preset[name].as_bool().ok_or(Error::InvalidRecord)?)
        };
    }
    let size = &preset["displayResolution"];
    if size.as_str().is_some_and(|s| !s.is_empty()) || size.as_f64().is_some_and(|n| n != 0.) {
        data["display_resolution"] = size.clone();
    }
    if data["is_mature"] == true {
        for (name, local) in [
            ("matureLevel", "mature_level"),
            ("matureClassification", "mature_classification"),
        ] {
            if let Some(value) = preset.get(name) {
                data[local] = value.clone();
            }
        }
    }
    let tags = if preset["defaultTags"].is_null() {
        json!([])
    } else {
        if !preset["defaultTags"]
            .as_array()
            .is_some_and(|t| t.iter().all(Value::is_string))
        {
            return Err(Error::InvalidRecord);
        }
        preset["defaultTags"].clone()
    };
    Ok(
        json!({"externalPublicationId":id,"assetId":scope.work,"externalAccountId":scope.account,
        "platform":"deviantart","externalContentId":format!("pending:{id}"),
        "externalTitle":content.title,"externalDescription":content.description,"externalTags":tags,
        "externalCollectionIds":[input.gallery],"targetStatus":target(input.target),"syncStatus":"pending_publish",
        "rawMetadataJson":data,"createdAt":input.now,"updatedAt":input.now}),
    )
}

fn canonical_copy(input: &DraftRequest<'_>, scope: Scope<'_>, source: &Value) -> Result<Value> {
    let mut data = source
        .get("rawMetadataJson")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !data.is_object() {
        return Err(Error::InvalidRecord);
    }
    data["metadataPolicy"] = json!("follow_standard");
    data["externalCollectionIds"] = json!([input.gallery]);
    data["targetStatus"] = json!(target(input.target));
    if let Some(v) = input.account.get("externalUsername") {
        data["externalUsername"] = v.clone();
    }
    let mut fields = json!({});
    for (k, name) in [
        ("externalTitle", "title"),
        ("externalDescription", "description"),
        ("externalTags", "tags"),
    ] {
        if let Some(value) = source.get(k) {
            fields[name] = value.clone();
        }
    }
    Ok(
        json!({"publicationId":source["externalPublicationId"],"tenantId":scope.tenant,
        "creatorId":scope.creator,"workId":scope.work,"destination":"deviantart",
        "integrationAccountId":scope.account,"status":"draft","visibility":"private",
        "remoteId":key(source,"externalContentId")?,"metadataOverrides":fields,
        "sync":{"status":"local_newer","localRevision":input.work["revision"]},
        "providerData":data,"createdAt":input.now,"updatedAt":input.now}),
    )
}

impl Inventory<'_> {
    fn draft_intents(&self, id: &str, input: &DraftRequest<'_>) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let others: Vec<_> = self.active().filter(|p| p["publicationId"] != id).collect();
        let unscoped = self.intent(None);
        let existing = self.intent(Some(id));
        let feature = self.regular(input.gallery);
        // Preserve the old account-wide choice on its only possible copy.
        if let Some(old) = unscoped {
            let mut intent = old.clone();
            if others.len() > 1
                || self
                    .intents
                    .iter()
                    .filter(|i| i["publicationId"].is_null())
                    .count()
                    != 1
            {
                return Err(Error::AmbiguousIntent);
            }
            if let [other] = others.as_slice() {
                let prior = key(other, "publicationId")?;
                if self.intent(Some(prior)).is_some() {
                    return Err(Error::AmbiguousIntent);
                }
                intent["publicationId"] = json!(prior);
            } else {
                if existing.is_some() {
                    return Err(Error::AmbiguousIntent);
                }
                intent["publicationId"] = json!(id);
                intent["gallerySelectionEditedAt"] = json!(input.now);
                intent["galleryExternalCollectionIds"] = json!([input.gallery]);
                intent["galleryFeature"] = json!(feature);
            }
            intent["updatedAt"] = json!(input.now);
            out.push(intent);
        }
        if existing.is_none() && (unscoped.is_none() || !others.is_empty()) {
            let next = format!("intent:{id}");
            if self
                .records
                .intents
                .iter()
                .any(|i| i["publicationIntentId"] == next)
            {
                return Err(Error::AmbiguousIntent);
            }
            let scope = self.scope;
            out.push(json!({"publicationIntentId":next,"publicationId":id,"tenantId":scope.tenant,"creatorId":scope.creator,
                "workId":scope.work,"destination":"deviantart","integrationAccountId":scope.account,
                "enabled":true,"desiredStatus":input.target.as_str(),"gallerySelectionEditedAt":input.now,
                "galleryExternalCollectionIds":[input.gallery],"galleryFeature":feature,
                "metadataPolicy":"follow_standard","createdAt":input.now,"updatedAt":input.now}));
        }
        Ok(out)
    }

    /// Prepare a local copy, preserving a previously observed remote ID.
    /// A later writer must revalidate access and content approval independently.
    pub fn draft(&self, input: DraftRequest<'_>) -> Result<Draft> {
        let scope = self.scope;
        let work = input.work;
        scope.check_work(work)?;
        scope.check_external(input.account)?;
        let owner = key(input.account, "userId")?;
        let subject = key(input.account, "externalUserId")?;
        if input.account["platform"] != "deviantart" || !valid(input.now) {
            return Err(Error::WrongScope);
        }
        if work["kind"] != "image"
            || !work["revision"].is_u64()
            || matches!(key(work, "status")?, "deleted" | "archived")
        {
            return Err(Error::UnavailableWork);
        }
        let gallery = *self
            .galleries
            .get(input.gallery)
            .ok_or(Error::UnverifiedGallery)?;
        key(gallery, "name")?;
        if self.access(input.gallery) == Access::Unverified {
            return Err(Error::UnverifiedGallery);
        }
        if input.preview && !self.regular(input.gallery) {
            return Err(Error::PreviewRequiresRegular);
        }
        let existing = self.remote.iter().find(|r| {
            !input.preview && r.membership.ids.len() == 1 && r.membership.ids[0] == input.gallery
        });
        let id = existing
            .map(|r| r.id.to_owned())
            .unwrap_or_else(|| stable_id(scope, subject, input.gallery));
        let saved = self
            .records
            .publications
            .iter()
            .find(|p| p["publicationId"] == id);
        let prior = self
            .records
            .remote
            .iter()
            .find(|r| r["externalPublicationId"] == id);
        if let Some(p) = saved {
            if !scope.selected(p)
                || p["status"] == "removed"
                || (p["providerData"]["galleryCopyPreview"] == true) != input.preview
            {
                return Err(Error::ConflictingCopy);
            }
            if !p["copy"].is_null() {
                return Err(Error::ManagedCopy);
            }
            if self.busy(p) {
                return Err(Error::InProgress {
                    galleries: vec![input.gallery.into()],
                });
            }
        }
        if prior.is_some_and(|p| {
            p["assetId"] != scope.work
                || p["syncStatus"] == "deleted"
                || p["rawMetadataJson"]
                    .get("galleryCopyPreview")
                    .is_some_and(|flag| flag != input.preview)
        }) {
            return Err(Error::ConflictingCopy);
        }
        let content = metadata::project(work).map_err(Error::Metadata)?;
        let remote = if prior.is_none() {
            Some(source_copy(&input, scope, &id, gallery, &content)?)
        } else {
            None
        };
        let source = prior.or(remote.as_ref()).ok_or(Error::InvalidRecord)?;
        let publication = match saved {
            None => Some(canonical_copy(&input, scope, source)?),
            Some(p)
                if p["providerData"]["galleryCopyLabel"]
                    .as_str()
                    .is_none_or(str::is_empty) =>
            {
                let mut next = p.clone();
                if next["providerData"].is_null() {
                    next["providerData"] = json!({});
                }
                if !next["providerData"].is_object() {
                    return Err(Error::InvalidRecord);
                }
                let data = &mut next["providerData"];
                data["galleryCopyLabel"] = gallery["name"].clone();
                data["galleryCopyPreview"] = json!(input.preview);
                data["galleryCopyAccess"] = gallery["accessType"].clone();
                next["updatedAt"] = json!(input.now);
                Some(next)
            }
            Some(_) => None,
        };
        let intents = self.draft_intents(&id, &input)?;
        let asset_if_absent = json!({"assetId":scope.work,"userId":owner,"creatorIdentityId":scope.creator,
            "assetType":"image","canonicalTitle":work["title"],"canonicalDescription":content.description,
            "visibility":"private","titleSyncPolicy":"mirrored","descriptionSyncPolicy":"mirrored",
            "createdAt":input.now,"updatedAt":input.now});
        Ok(Draft {
            publication_id: id,
            created: saved.is_none(),
            remote,
            publication,
            intents,
            asset_if_absent,
        })
    }
}
