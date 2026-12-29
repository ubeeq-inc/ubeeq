//! A version selected by the host's durable asset journal. Source files
//! have a separate cancellation protocol and may only use their Session.
use super::*;

/// Immutable physical target for a completed, private generated asset.
///
/// The caller must authorize the operation, persist its intent and derive
/// the expected key independently from the trusted owner and generation.
/// Never build the request or the expected key from an HTTP parameter.
/// This type grants neither logical deletion nor any accounting credit.
pub struct OwnedAssetVersion(Removal);

impl OwnedAssetVersion {
    /// Bind an existing OwnedVersionRemovalRequest to its configured home.
    /// Rebuild this binding from the original journal on each recovery.
    pub fn bind(scope: Scope<'_>, expected_key: &str, request: &Value) -> Result<Self> {
        scope.validate()?;
        let prefix = format!("cells/{}/creators/{}/", scope.cell, scope.creator);
        let path = expected_key.strip_prefix(&prefix).ok_or(Error::Scope)?;
        if expected_key.len() > 1024
            || path
                .split('/')
                .any(|v| v.is_empty() || v == "." || v == "..")
            || path
                .chars()
                .any(|c| c.is_ascii_control() || matches!(c, '%' | '\\'))
            || path.split('/').next() == Some("originals")
            || request["cellId"] != scope.cell
            || request["creatorId"] != scope.creator
        {
            return Err(Error::Scope);
        }
        let object = &request["object"];
        let upload = &request["upload"];
        if object["bucket"] != scope.bucket
            || object["key"] != expected_key
            || object["scope"] != "private"
        {
            return Err(Error::Scope);
        }
        if text(&object["versionId"])? == "null"
            || natural(&object["byteLength"])? == 0
            || !valid_digest(&object["checksum"])
        {
            return Err(Error::InvalidRecord);
        }
        text(&object["contentType"])?;
        instant(text(&object["writtenAt"])?)?;
        text(&upload["uploadId"])?;
        instant(text(&upload["expiresAt"])?)?;
        if [
            "bucket",
            "key",
            "contentType",
            "byteLength",
            "checksum",
            "scope",
        ]
        .iter()
        .any(|&field| upload["object"][field] != object[field])
        {
            return Err(Error::Conflict);
        }
        Ok(Self(Removal::bind_receipt(scope, object, upload)))
    }
    pub fn verify_scope(&self, scope: Scope<'_>) -> Result<()> {
        self.0.verify_scope(scope)
    }
    pub fn request(&self) -> &Value {
        self.0.request()
    }
    pub fn fingerprint(&self) -> &str {
        self.0.fingerprint()
    }
    pub fn absence(&self, proof: &Value) -> Result<Absence> {
        self.0.absence(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &str = "cells/cell/creators/owner/previews/generated-1";
    const AT: &str = "2026-01-10T14:30:00.000Z";
    fn scope() -> Scope<'static> {
        Scope {
            instance: "instance",
            tenant: "tenant",
            creator: "owner",
            cell: "cell",
            region: "region",
            bucket: "private",
        }
    }
    fn request(key: &str) -> Value {
        let object = json!({"bucket":"private","key":key,"contentType":"video/mp4","byteLength":7,
            "checksum":digest(b"content"),"scope":"private"});
        let mut receipt = object.clone();
        receipt["versionId"] = json!("content-1");
        receipt["writtenAt"] = json!(AT);
        json!({"object":receipt,"upload":{"uploadId":"private-ticket","expiresAt":AT,"object":object},
            "cellId":"cell","creatorId":"owner"})
    }

    #[test]
    fn an_independent_key_and_the_same_trusted_home_are_required() {
        let input = request(KEY);
        let target = OwnedAssetVersion::bind(scope(), KEY, &input).unwrap();
        assert_eq!(target.request(), &input);
        target.verify_scope(scope()).unwrap();
        for changed in [
            Scope {
                cell: "cell-2",
                ..scope()
            },
            Scope {
                instance: "other",
                ..scope()
            },
            Scope {
                tenant: "other",
                ..scope()
            },
            Scope {
                creator: "other",
                ..scope()
            },
            Scope {
                region: "other",
                ..scope()
            },
            Scope {
                bucket: "other",
                ..scope()
            },
        ] {
            assert!(target.verify_scope(changed).is_err());
        }
        assert!(OwnedAssetVersion::bind(scope(), KEY, &request(&format!("{KEY}-2"))).is_err());
        for path in [
            "",
            "originals/instance-xx/a/source",
            "../a",
            "preview//a",
            "preview/./x",
            "%2e%2e/x",
            "x\\y",
            "x\u{7f}y",
        ] {
            let key = format!("cells/cell/creators/owner/{path}");
            assert!(OwnedAssetVersion::bind(scope(), &key, &request(&key)).is_err());
        }
        for key in [
            "cells/cell/creators/ownerX/previews/asset",
            "cells/other/creators/owner/previews/asset",
        ] {
            assert!(OwnedAssetVersion::bind(scope(), key, &request(key)).is_err());
        }
    }

    #[test]
    fn incomplete_or_mismatched_receipts_do_not_bind() {
        for (pointer, value) in [
            ("/object/versionId", json!("null")),
            ("/object/versionId", Value::Null),
            ("/object/writtenAt", json!("2026-01-10")),
            ("/object/contentType", json!("")),
            ("/object/byteLength", json!(0)),
            ("/object/byteLength", json!(MAX_SAFE + 1)),
            ("/object/scope", json!("public")),
            ("/object/checksum", json!("unknown")),
            ("/object/bucket", json!("other")),
            ("/upload/expiresAt", json!("later")),
            ("/upload/uploadId", json!(" ")),
            ("/upload/object/checksum", json!(digest(b"other"))),
            ("/upload/object/contentType", json!("image/jpeg")),
            ("/upload/object/byteLength", json!(10)),
            ("/upload/object/scope", json!("public")),
            ("/upload/object/key", json!("different")),
            ("/upload/object/bucket", json!("other")),
            ("/creatorId", json!("other")),
            ("/cellId", json!("other")),
        ] {
            let mut input = request(KEY);
            *input.pointer_mut(pointer).unwrap() = value;
            assert!(
                OwnedAssetVersion::bind(scope(), KEY, &input).is_err(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn absence_cannot_move_to_a_different_version_or_upload() {
        let input = request(KEY);
        let target = OwnedAssetVersion::bind(scope(), KEY, &input).unwrap();
        let mut proof = json!({"schemaVersion":1,"state":"absent","targetFingerprint":target.fingerprint(),
            "proofId":digest(b"absent"),"observedAt":AT,
            "fence":{"kind":"local-upload-seal","uploadId":"private-ticket","proofId":digest(b"seal"),"closedAt":AT}});
        assert_eq!(target.absence(&proof).unwrap().proof(), &proof);
        for pointer in ["/object/versionId", "/upload/uploadId"] {
            let mut changed = input.clone();
            *changed.pointer_mut(pointer).unwrap() = json!("new");
            let other = OwnedAssetVersion::bind(scope(), KEY, &changed).unwrap();
            assert!(other.absence(&proof).is_err());
        }
        proof["fence"]["uploadId"] = json!("crossed");
        assert!(target.absence(&proof).is_err());
        proof["fence"] = json!({"kind":"s3-current-version","object":{
            "bucket":"private","key":KEY,"versionId":"content-1","byteLength":0,
            "scope":"private","contentType":"application/octet-stream","checksum":digest(&[]),"writtenAt":AT}});
        assert!(target.absence(&proof).is_err());
        proof["fence"]["object"]["versionId"] = json!("distinct-fence");
        target.absence(&proof).unwrap();
        proof["fence"]["object"]["byteLength"] = json!(1);
        assert!(target.absence(&proof).is_err());
    }
}
