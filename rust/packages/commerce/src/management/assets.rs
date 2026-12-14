//! Creator uploads. Reserve under a creator storage lock before writing bytes.
//! Failed or ambiguous puts leave a durable, non-readable reservation.
use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use publication::{Failure, Response};

const INVALID: Failure = (400, "invalid_asset");
pub struct Upload {
    scope: V,
    id: String,
    object: V,
    label: String,
    source: Option<V>,
    public: bool,
    bytes: Vec<u8>,
}
impl Upload {
    pub(crate) fn collection(scope: V, input: V, object: V, bytes: Vec<u8>) -> Result<Self> {
        let id = key(json!([
            "collection-asset",
            scope["ownerId"],
            scope["environment"],
            input
        ]));
        Ok(Self {
            scope,
            id,
            object,
            bytes,
            public: false,
            label: input["label"]
                .as_str()
                .ok_or(Error::InvalidRecord)?
                .to_owned(),
            source: Some(input["source"].clone()),
        })
    }
    pub fn scope(&self) -> &V {
        &self.scope
    }
    pub fn object(&self) -> &V {
        &self.object
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    fn matches_object(&self, row: &V) -> bool {
        // Only the storage version may change, and only at confirmation.
        if row["uploadPending"] == true {
            return row["objectId"] == self.object.to_string();
        }
        let Some(mut saved) = row["objectId"]
            .as_str()
            .and_then(|s| serde_json::from_str::<V>(s).ok())
        else {
            return false;
        };
        if !saved["versionId"].as_str().is_some_and(valid_version) {
            return false;
        }
        saved["versionId"] = self.object["versionId"].clone();
        saved == self.object
    }
    fn matches(&self, row: &V) -> bool {
        same(&self.scope, row)
            && row["id"] == self.id
            && row.get("source") == self.source.as_ref()
            && row["label"] == self.label
            && row["publicPreview"] == self.public
            && self.matches_object(row)
            && ["byteLength", "checksum", "contentType"]
                .iter()
                .all(|k| row[*k] == self.object[*k])
    }
}
fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.trim() == version
        && version != "null"
        && !version.chars().any(char::is_control)
}
fn mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[255, 216, 255]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}
impl Manager<'_> {
    pub fn upload(&self, body: &V) -> std::result::Result<Upload, Failure> {
        let env = &body["environment"];
        if !matches!(env.as_str(), Some("live" | "sandbox")) {
            return Err((400, "invalid_environment"));
        }
        let encoded = body["base64"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 7 * 1024 * 1024)
            .ok_or(INVALID)?;
        let bytes = STANDARD
            .decode(encoded)
            .or_else(|_| STANDARD_NO_PAD.decode(encoded))
            .map_err(|_| INVALID)?;
        if bytes.is_empty() || bytes.len() > 5 * 1024 * 1024 {
            return Err(INVALID);
        }
        let content_type = mime(&bytes);
        let public = body["publicPreview"] == true;
        if public && !content_type.starts_with("image/") {
            return Err((400, "public_preview_image_required"));
        }
        let name = body["label"]
            .as_str()
            .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 10000)
            .ok_or((400, "invalid_request"))?;
        let label = String::from_utf16_lossy(&name.encode_utf16().take(200).collect::<Vec<_>>());
        let scope =
            json!({"deploymentId":self.0.deployment,"ownerId":self.0.owner,"environment":env});
        let checksum = digest(&bytes);
        let request = if let Some(raw) = body.get("requestId") {
            json!(
                raw.as_str()
                    .filter(|s| (8..=200).contains(&s.len())
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
                    .ok_or((400, "invalid_idempotency_key"))?
            )
        } else {
            json!([checksum, label, public])
        };
        let id = key(json!(["commerce-upload", scope, request]));
        let segment = |s: &str| {
            !matches!(s, "." | ".." | "")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        };
        if !segment(self.0.deployment) || !segment(self.0.owner) {
            return Err(INVALID);
        }
        let path = format!(
            "cells/{}/creators/{}/uploads/commerce-{id}",
            self.0.deployment, self.0.owner
        );
        let object = json!({"bucket":self.0.deployment,"scope":"private","key":path,"versionId":checksum,"checksum":checksum,"byteLength":bytes.len(),"contentType":content_type});
        Ok(Upload {
            scope,
            id,
            object,
            bytes,
            label,
            source: None,
            public,
        })
    }
    fn asset_audit(&self, tx: &impl Transaction, row: &V, action: &str, at: &str) -> Result<()> {
        tx.insert(
            "audit",
            &extend(
                base(row, &Uuid::new_v4().to_string(), at),
                json!({"actorId":self.0.subject,"action":action,"resourceId":row["id"]}),
            ),
            None,
        )
    }
    pub fn reserve_upload(
        &self,
        tx: &impl Transaction,
        upload: &Upload,
        limit: u64,
        now: OffsetDateTime,
    ) -> Result<Response> {
        if self.0.deployment != tx.deployment() || !self.owns(upload.scope()) {
            return Err(Error::ForeignScope);
        }
        if let Some(existing) = tx.get("asset", &upload.id)? {
            return Ok(if upload.matches(&existing) {
                Ok(existing)
            } else {
                Err((409, "idempotency_conflict"))
            });
        }
        let mut total = upload.bytes.len() as u64;
        for asset in tx.list("asset")?.iter().filter(|a| self.owns(a)) {
            if upload.source.is_some()
                && same(asset, &upload.scope)
                && asset["state"] == "available"
                && asset["publicPreview"] == false
                && asset.get("source") == upload.source.as_ref()
                && upload.matches_object(asset)
                && asset["label"] == upload.label
                && asset["checksum"] == upload.object["checksum"]
            {
                return Ok(Ok(asset.clone()));
            }
            if asset["checksum"] == upload.object["checksum"]
                && asset["publicPreview"] != upload.public
            {
                return Ok(Err((400, "public_preview_requires_separate_derivative")));
            }
            total = total
                .checked_add(asset["byteLength"].as_u64().ok_or(Error::InvalidRecord)?)
                .ok_or(Error::InvalidRecord)?;
        }
        if total > limit {
            return Ok(Err((409, "creator_storage_limit")));
        }
        let at = stamp(now)?;
        let mut row = extend(
            base(upload.scope(), &upload.id, &at),
            json!({"label":upload.label,"contentType":upload.object["contentType"],"byteLength":upload.bytes.len(),"checksum":upload.object["checksum"],"objectId":upload.object.to_string(),"state":"preparing","uploadPending":true,"publicPreview":upload.public}),
        );
        if let Some(source) = &upload.source {
            row["source"] = source.clone();
        }
        tx.insert("asset", &row, None)?;
        self.asset_audit(tx, &row, "asset.reserve", &at)?;
        Ok(Ok(row))
    }
    /// Call only after a verified put or matching private object checksum and length.
    pub fn confirm_upload(
        &self,
        tx: &impl Transaction,
        upload: &Upload,
        now: OffsetDateTime,
    ) -> Result<V> {
        self.confirm_upload_version(tx, upload, string(&upload.object["versionId"])?, now)
    }

    /// Confirm a verified private write with its immutable storage version.
    /// Never accept a version from the caller's HTTP request.
    pub fn confirm_upload_version(
        &self,
        tx: &impl Transaction,
        upload: &Upload,
        version: &str,
        now: OffsetDateTime,
    ) -> Result<V> {
        if !valid_version(version) {
            return Err(Error::Storage);
        }
        if self.0.deployment != tx.deployment() || !self.owns(upload.scope()) {
            return Err(Error::ForeignScope);
        }
        let mut row = tx.get("asset", &upload.id)?.ok_or(Error::StaleRevision)?;
        if !upload.matches(&row) {
            return Err(Error::StaleRevision);
        }
        let mut receipt = upload.object.clone();
        receipt["versionId"] = json!(version);
        if row["uploadPending"] != true {
            if row["objectId"] != receipt.to_string() {
                return Err(Error::StaleRevision);
            }
            return Ok(row);
        }
        if row["state"] != "preparing" {
            return Err(Error::StaleRevision);
        }
        let at = stamp(now)?;
        row.as_object_mut()
            .ok_or(Error::InvalidRecord)?
            .shift_remove("uploadPending");
        row["objectId"] = json!(receipt.to_string());
        row["state"] = json!("available");
        row["updatedAt"] = json!(at);
        tx.update("asset", &row)?;
        self.asset_audit(tx, &row, "asset.register", &at)?;
        Ok(row)
    }
    pub fn availability(
        &self,
        tx: &impl Transaction,
        id: &str,
        available: bool,
        now: OffsetDateTime,
    ) -> Result<Response> {
        if self.0.deployment != tx.deployment() {
            return Err(Error::ForeignScope);
        }
        let Some(mut asset) = tx
            .get("asset", id)?
            .filter(|r| self.owns(r) && r["id"] == id)
        else {
            return Ok(Err((404, "asset_not_found")));
        };
        if asset["uploadPending"] == true {
            return Ok(Err((409, "asset_upload_pending")));
        }
        asset["state"] = json!(if available {
            "available"
        } else {
            "unavailable"
        });
        tx.update("asset", &asset)?;
        for mut pack in tx.list("package")?.into_iter().filter(|p| same(p, &asset)) {
            let Some(offer) = tx.get("offer", string(&pack["offerVersionId"])?)? else {
                continue;
            };
            if !same(&asset, &offer) {
                return Err(Error::ForeignScope);
            }
            let files = array(&offer["files"])?;
            if !files.iter().any(|f| f == id) {
                continue;
            }
            let mut ready = true;
            for file in files {
                ready &= tx.get("asset", string(file)?)?.is_some_and(|r| {
                    same(&asset, &r) && r["state"] == "available" && r["uploadPending"] != true
                });
            }
            let package_asset = tx.get("asset", string(&pack["assetId"])?)?;
            let built = package_asset
                .as_ref()
                .is_some_and(|a| string(&a["objectId"]).is_ok());
            let (state, asset_state) = if !ready {
                ("unavailable", "unavailable")
            } else if built {
                ("ready", "available")
            } else {
                ("preparing", "preparing")
            };
            pack["state"] = json!(state);
            tx.update("package", &pack)?;
            if let Some(mut a) = package_asset {
                if !same(&asset, &a) || a["uploadPending"] == true {
                    return Err(Error::ForeignScope);
                }
                a["state"] = json!(asset_state);
                tx.update("asset", &a)?;
            }
        }
        self.asset_audit(tx, &asset, "asset.availability", &stamp(now)?)?;
        Ok(Ok(json!({"updated":true})))
    }
}
