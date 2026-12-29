use super::*;
mod asset;
pub use asset::OwnedAssetVersion;

/// An immutable removal target, derived exclusively from a validated journal.
pub struct Removal {
    request: Value,
    fingerprint: String,
    binding: String,
}
/// Verified absence for exactly one version. This proof never authorizes
/// deleting the upload fence, a newer version, or an unrelated original.
pub struct Absence(Value);

impl Absence {
    pub fn proof(&self) -> &Value {
        &self.0
    }
}
fn binding(scope: Scope<'_>) -> String {
    evidence(&json!([
        scope.instance,
        scope.tenant,
        scope.cell,
        scope.creator,
        scope.region,
        scope.bucket
    ]))
}

impl Removal {
    /// Compare with trusted storage configuration. This check also covers
    /// identities that are deliberately absent from the provider wire format.
    pub fn verify_scope(&self, scope: Scope<'_>) -> Result<()> {
        scope.validate()?;
        if self.binding != binding(scope) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(crate) fn from_session(session: &Session<'_>) -> Result<Self> {
        if !matches!(session.phase(), Phase::Retained | Phase::Completed) {
            return Err(Error::Conflict);
        }
        let scope = session.scope();
        let v = session.value();
        let obj = &v["completedObject"];
        let upload = &v["provider"];
        session.verify_receipt(obj)?;
        Ok(Self::bind_receipt(scope, obj, upload))
    }
    fn bind_receipt(scope: Scope<'_>, obj: &Value, upload: &Value) -> Self {
        let request =
            json!({"object":obj,"upload":upload,"cellId":scope.cell,"creatorId":scope.creator});
        let fingerprint = evidence(&json!([
            scope.cell,
            scope.creator,
            obj["bucket"],
            obj["key"],
            obj["versionId"],
            obj["contentType"],
            obj["byteLength"],
            obj["checksum"],
            obj["scope"],
            obj["writtenAt"],
            upload["uploadId"],
            upload["expiresAt"]
        ]));
        Self {
            request,
            fingerprint,
            binding: binding(scope),
        }
    }
    pub fn request(&self) -> &Value {
        &self.request
    }
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn absence(&self, proof: &Value) -> Result<Absence> {
        if proof["schemaVersion"] != 1
            || proof["state"] != "absent"
            || proof["targetFingerprint"] != self.fingerprint
            || !valid_digest(&proof["proofId"])
        {
            return Err(Error::InvalidRecord);
        }
        let observed = instant(text(&proof["observedAt"])?)?;
        let fence = &proof["fence"];
        match text(&fence["kind"])? {
            "local-upload-seal" => {
                if fence["uploadId"] != self.request["upload"]["uploadId"]
                    || !valid_digest(&fence["proofId"])
                    || instant(text(&fence["closedAt"])?)? > observed
                {
                    return Err(Error::Conflict);
                }
            }
            "s3-current-version" => {
                let v = &fence["object"];
                let original = &self.request["object"];
                if v["bucket"] != original["bucket"]
                    || v["key"] != original["key"]
                    || text(&v["versionId"])? == "null"
                    || v["versionId"] == original["versionId"]
                    || v["byteLength"] != 0
                    || v["scope"] != "private"
                    || v["contentType"] != "application/octet-stream"
                    || v["checksum"] != digest(&[])
                    || instant(text(&v["writtenAt"])?)? > observed
                {
                    return Err(Error::Conflict);
                }
            }
            _ => return Err(Error::InvalidRecord),
        }
        Ok(Absence(proof.clone()))
    }
    pub(crate) fn verify_checkpoint(&self, saved: &Value) -> Result<()> {
        instant(text(&saved["requestedAt"])?)?;
        instant(text(&saved["cancellation"]["requestedAt"])?)?;
        text(&saved["cancellation"]["requestedByUserId"])?;
        if saved["schemaVersion"] != 1
            || saved["request"] != self.request
            || saved["targetFingerprint"] != self.fingerprint
        {
            return Err(Error::Conflict);
        }
        if let Some(proof) = saved.get("proof") {
            self.absence(proof)?;
        }
        if let Some(at) = saved.get("accountedAt") {
            instant(text(at)?)?;
            if saved.get("proof").is_none() {
                return Err(Error::Conflict);
            }
        }
        Ok(())
    }
}

impl Session<'_> {
    /// Prepare the intent. The store must compare both original records and
    /// commit the returned value before the storage adapter can be called.
    pub fn removal_intent(&self, file: &Value, now: &str) -> Result<Value> {
        self.verify_file(file)?;
        instant(now)?;
        let cancellation = &file["cancellation"];
        if file["uploadState"] != "cancelled" {
            return Err(Error::Conflict);
        }
        instant(text(&cancellation["requestedAt"])?)?;
        text(&cancellation["requestedByUserId"])?;
        let marker = json!({"requestedAt":cancellation["requestedAt"],"requestedByUserId":cancellation["requestedByUserId"]});
        let target = Removal::from_session(self)?;
        if let Some(removal) = self.value().get("removal") {
            if removal["cancellation"] != marker {
                return Err(Error::Conflict);
            }
            return Ok(removal.clone());
        }
        Ok(
            json!({"schemaVersion":1,"targetFingerprint":target.fingerprint(),"requestedAt":now,
            "cancellation":marker,"request":target.request()}),
        )
    }

    /// Only the committed intent authorizes an adapter request. No object
    /// paths or version IDs come from the caller.
    pub(crate) fn committed_removal(&self, file: &Value) -> Result<Removal> {
        let saved = self.value().get("removal").ok_or(Error::Conflict)?;
        self.removal_intent(file, text(&saved["requestedAt"])?)?;
        if saved.get("proof").is_some() {
            return Err(Error::Conflict);
        }
        Removal::from_session(self)
    }

    pub fn removal_accounting(&self) -> Result<Value> {
        let removal = &self.value()["removal"];
        let proof = removal.get("proof").ok_or(Error::Conflict)?;
        Removal::from_session(self)?.absence(proof)?;
        Ok(
            json!({"creatorId":self.scope().creator,"operation":"upload.original",
            "originalIdempotencyKey":self.accounting_key(),"storageBytesRemoved":self.value()["completedObject"]["byteLength"],
            "proofId":proof["proofId"],"observedAt":proof["observedAt"]}),
        )
    }
}
