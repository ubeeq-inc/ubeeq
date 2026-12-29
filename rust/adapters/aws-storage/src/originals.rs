//! S3 binding for private originals under the retained upload journal.
//! The caller owns the current data home, client and durable transaction.
//! No request chooses an object, a version, or a storage credential.
use crate::{UploadAdapter, checksum, decode_id, hash, native::AwsS3, stamp, within};
use aws_sdk_s3::{
    Client, operation::head_object::HeadObjectOutput, primitives::ByteStream, types::ChecksumMode,
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use ubeeq_source_uploads::{
    Absence, Error, Originals, OwnedAssetVersion, Phase, Removal, Result, Scope, Seal, Session,
};

/// Construct only from the same trusted host configuration that issues uploads.
/// Scope and optional prefix are restrictions, never defaults from a job.
pub struct OriginalStorage<'a> {
    client: &'a Client,
    scope: Scope<'a>,
    prefix: Option<&'a str>,
}

impl<'a> OriginalStorage<'a> {
    pub fn new(client: &'a Client, scope: Scope<'a>, prefix: Option<&'a str>) -> Result<Self> {
        scope.validate()?;
        if client.config().region().map(|v| v.as_ref()) != Some(scope.region)
            || prefix.is_some_and(|p| p.trim().is_empty())
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            client,
            scope,
            prefix,
        })
    }

    fn ticket<'b>(&self, upload: &'b Value) -> Result<&'b str> {
        let id = upload["uploadId"].as_str().ok_or(Error::InvalidRecord)?;
        let object = &upload["object"];
        let key = object["key"].as_str().ok_or(Error::InvalidRecord)?;
        // The provider may otherwise decode another key in this very same
        // Creator. Check *before* calling complete, seal or remove.
        if self.prefix.is_some_and(|p| !within(key, p))
            || decode_id(id).map_err(|_| Error::InvalidRecord)?.value() != object
        {
            return Err(Error::Conflict);
        }
        let parts = upload["parts"].as_array().ok_or(Error::InvalidRecord)?;
        if parts.len() != 1
            || parts[0]["partNumber"] != 1
            || parts[0]["headers"]["if-none-match"] != "*"
        {
            return Err(Error::InvalidRecord);
        }
        Ok(id)
    }

    fn issued<'b>(&self, s: &Session<'b>, phase: Phase) -> Result<&'b str> {
        if s.scope() != self.scope || s.phase() != phase {
            return Err(Error::Scope);
        }
        self.ticket(&s.value()["provider"])
    }

    fn adapter(&self) -> (UploadAdapter<AwsS3>, crate::Scope) {
        let adapter = UploadAdapter::new(
            AwsS3::new(self.client.clone()),
            self.scope.bucket.into(),
            Some(self.scope.cell.into()),
        );
        let scope = crate::Scope {
            cell_id: self.scope.cell.into(),
            creator_id: self.scope.creator.into(),
        };
        (adapter, scope)
    }
    /// Sign the exact private capability produced by upload admission. The
    /// bound host supplies the file ID and clock. No request controls the
    /// bucket, Creator, home cell, or the signature lifetime.
    pub async fn issue(&self, file: &str, request: &Value, now: OffsetDateTime) -> Result<Value> {
        let object = &request["object"];
        let key = self.scope.object_key(file)?;
        if request["idempotencyKey"] != self.scope.journal_id(file)?
            || object["key"] != key
            || object["bucket"] != self.scope.bucket
            || object["scope"] != "private"
            || self.prefix.is_some_and(|p| !within(&key, p))
        {
            return Err(Error::Scope);
        }
        let expires = request["expiresAt"].as_str().ok_or(Error::InvalidRecord)?;
        let end = OffsetDateTime::parse(expires, &time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::InvalidRecord)?;
        // The adapter signs in whole seconds. Never round the final fraction
        // of a second up beyond the saved capability's deadline.
        let remaining = end - now;
        if remaining < time::Duration::seconds(1)
            || remaining
                > time::Duration::milliseconds(ubeeq_source_uploads::admission::MAX_LIFETIME_MS)
            || request["checksumAlgorithm"] != "sha256"
            || object["byteLength"]
                .as_u64()
                .is_none_or(|n| n == 0 || n > 9_007_199_254_740_991)
            || object.as_object().is_none_or(|o| o.len() != 6)
            || object["contentType"]
                .as_str()
                .is_none_or(|t| t.is_empty() || t.chars().any(char::is_control))
            || object["checksum"].as_str().is_none_or(|s| {
                s.len() != 64
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
        {
            return Err(Error::InvalidRecord);
        }
        let document = crate::document::Document::parse(&object.to_string())
            .map_err(|_| Error::InvalidRecord)?;
        let (adapter, _) = self.adapter();
        let upload = adapter
            .initiate(document, expires, false, now)
            .await
            .map_err(|_| Error::Unavailable)?
            .to_json();
        if upload["object"] != *object || upload["expiresAt"] != expires {
            return Err(Error::Conflict);
        }
        self.ticket(&upload)?;
        Ok(upload)
    }

    /// The direct upload protocol has no separate mutation step. Completion
    /// verifies the conditional write through the provider's object metadata.
    pub async fn finish_provider(&self, session: &Session<'_>) -> Result<Value> {
        self.recover_completion(session)
            .await?
            .ok_or(Error::Unavailable)
    }

    /// Independently confirm a winning completion. A different current
    /// version, even with identical bytes, cannot prove this journal.
    pub async fn read_version(&self, session: &Session<'_>) -> Result<Option<Value>> {
        let id = self.issued(session, Phase::Completed)?;
        let object = self.confirm(session, id).await?;
        if object
            .as_ref()
            .is_some_and(|v| *v != session.value()["completedObject"])
        {
            return Err(Error::Conflict);
        }
        Ok(object)
    }

    async fn confirm(&self, s: &Session<'_>, id: &str) -> Result<Option<Value>> {
        let (adapter, scope) = self.adapter();
        let o = &s.value()["object"];
        let checksum = o["checksum"].as_str().ok_or(Error::InvalidRecord)?;
        let bytes = o["byteLength"].as_u64().ok_or(Error::InvalidRecord)?;
        let Some(completed) = adapter
            .recover_completion(&scope, id, checksum, bytes)
            .await
            .map_err(|_| Error::Unavailable)?
        else {
            return Ok(None);
        };
        s.verify_receipt(completed.value())?;
        Ok(Some(completed.value().clone()))
    }
}

impl Originals for OriginalStorage<'_> {
    async fn recover_completion(&self, s: &Session<'_>) -> Result<Option<Value>> {
        let id = self.issued(s, Phase::Issued)?;
        self.confirm(s, id).await
    }
    async fn seal(&self, s: &Session<'_>) -> Result<Seal> {
        let id = self.issued(s, Phase::Closing)?;
        let (adapter, scope) = self.adapter();
        let value = adapter
            .seal(&scope, id)
            .await
            .map_err(|_| Error::Uncertain)?;
        if value["state"] == "completed" {
            s.verify_receipt(&value["object"])?;
            return Ok(Seal::Completed(value["object"].clone()));
        }
        s.verify_seal(&value)?;
        Ok(Seal::Sealed(value))
    }
    async fn remove_owned(&self, target: &Removal) -> Result<Value> {
        target.verify_scope(self.scope)?;
        let proof = self
            .remove_bound(target.request(), target.fingerprint())
            .await?;
        target.absence(&proof)?;
        Ok(proof)
    }
}

impl OriginalStorage<'_> {
    /// Remove only the generated version named in a prior authorized,
    /// persisted intent. Keep the zero-byte conditional-write fence.
    /// Reconcile an uncertain outcome with this exact same target.
    pub async fn remove_owned_asset(&self, target: &OwnedAssetVersion) -> Result<Absence> {
        target.verify_scope(self.scope)?;
        let proof = self
            .remove_bound(target.request(), target.fingerprint())
            .await?;
        target.absence(&proof)
    }

    async fn remove_bound(&self, request: &Value, fingerprint: &str) -> Result<Value> {
        self.ticket(&request["upload"])?;
        let original = &request["object"];
        let version = original["versionId"].as_str().ok_or(Error::InvalidRecord)?;
        let key = original["key"].as_str().ok_or(Error::InvalidRecord)?;
        let op = BoundVersion {
            client: self.client,
            bucket: self.scope.bucket,
            key,
            version,
            original,
            fingerprint,
        };
        let fence = op.install().await?;
        op.remove_verified().await?;
        // A concurrent replacement invalidates this proof even if the
        // original is now absent. Do not issue a credit for an unknown state.
        let current = op.head(None).await?.ok_or(Error::Uncertain)?;
        if op.fence(&current)?.as_ref() != Some(&fence) {
            return Err(Error::Uncertain);
        }
        let observed = stamp(OffsetDateTime::now_utc()).map_err(|_| Error::Uncertain)?;
        let proof_id = hash(
            json!([
                fingerprint,
                fence["versionId"],
                "actual-version-404",
                observed
            ])
            .to_string(),
        );
        let proof = json!({"schemaVersion":1,"state":"absent","targetFingerprint":fingerprint,
            "proofId":proof_id,"observedAt":observed,"fence":{"kind":"s3-current-version","object":fence}});
        Ok(proof)
    }
}

struct BoundVersion<'a> {
    client: &'a Client,
    bucket: &'a str,
    key: &'a str,
    version: &'a str,
    original: &'a Value,
    fingerprint: &'a str,
}

fn written(head: &HeadObjectOutput) -> Result<String> {
    let ms = head
        .last_modified()
        .ok_or(Error::InvalidRecord)?
        .to_millis()
        .map_err(|_| Error::InvalidRecord)?;
    let time = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|_| Error::InvalidRecord)?;
    stamp(time).map_err(|_| Error::InvalidRecord)
}

fn metadata<'a>(head: &'a HeadObjectOutput, key: &str) -> Option<&'a str> {
    head.metadata()?.get(key).map(String::as_str)
}

impl BoundVersion<'_> {
    async fn head(&self, version: Option<&str>) -> Result<Option<HeadObjectOutput>> {
        let response = self
            .client
            .head_object()
            .bucket(self.bucket)
            .key(self.key)
            .set_version_id(version.map(str::to_owned))
            .checksum_mode(ChecksumMode::Enabled)
            .send()
            .await;
        match response {
            Ok(head) => Ok(Some(head)),
            Err(error)
                if error.as_service_error().is_some()
                    && error
                        .raw_response()
                        .is_some_and(|r| r.status().as_u16() == 404) =>
            {
                Ok(None)
            }
            Err(_) => Err(Error::Unavailable),
        }
    }

    fn verify_original(&self, head: &HeadObjectOutput) -> Result<()> {
        let o = self.original;
        let sum = o["checksum"].as_str().ok_or(Error::InvalidRecord)?;
        if head.version_id() != Some(self.version)
            || head.content_length() != o["byteLength"].as_i64()
            || head.content_type() != o["contentType"].as_str()
            || metadata(head, "checksum") != Some(sum)
            || metadata(head, "scope") != Some("private")
            || head.checksum_sha256() != Some(checksum(sum).as_str())
            || o["writtenAt"] != written(head)?
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn fence(&self, head: &HeadObjectOutput) -> Result<Option<Value>> {
        if metadata(head, "ubeeq-owned-removal") != Some(self.fingerprint) {
            return Ok(None);
        }
        let version = head.version_id().ok_or(Error::Conflict)?;
        let empty = hash([]);
        let media = "application/octet-stream";
        if version == self.version
            || version == "null"
            || version.trim().is_empty()
            || head.content_length() != Some(0)
            || head.content_type() != Some(media)
            || metadata(head, "scope") != Some("private")
            || metadata(head, "checksum") != Some(empty.as_str())
            || head.checksum_sha256() != Some(checksum(&empty).as_str())
        {
            return Err(Error::Conflict);
        }
        Ok(Some(
            json!({"bucket":self.bucket,"key":self.key,"versionId":version,
            "byteLength":0,"scope":"private","checksum":empty,"contentType":media,
            "writtenAt":written(head)?}),
        ))
    }

    async fn install(&self) -> Result<Value> {
        let empty = hash([]);
        for _ in 0..5 {
            let put = self
                .client
                .put_object()
                .bucket(self.bucket)
                .key(self.key)
                .content_length(0)
                .content_type("application/octet-stream")
                .checksum_sha256(checksum(&empty))
                .metadata("ubeeq-owned-removal", self.fingerprint)
                .metadata("scope", "private")
                .metadata("checksum", &empty)
                .metadata("bytelength", "0")
                .body(ByteStream::from_static(&[]));
            let put = if let Some(head) = self.head(None).await? {
                if let Some(fence) = self.fence(&head)? {
                    return Ok(fence);
                }
                self.verify_original(&head)?;
                let etag = head
                    .e_tag()
                    .filter(|e| !e.trim().is_empty() && *e != "*")
                    .ok_or(Error::Conflict)?;
                put.if_match(etag)
            } else {
                put.if_none_match("*")
            };
            if let Err(e) = put.send().await
                && !e
                    .raw_response()
                    .is_some_and(|r| matches!(r.status().as_u16(), 409 | 412))
            {
                return Err(Error::Uncertain);
            }
        }
        Err(Error::Uncertain)
    }

    async fn remove_verified(&self) -> Result<()> {
        if let Some(head) = self.head(Some(self.version)).await? {
            self.verify_original(&head)?;
            let sent = self
                .client
                .delete_object()
                .bucket(self.bucket)
                .key(self.key)
                .version_id(self.version)
                .send()
                .await;
            if sent.is_err() && self.head(Some(self.version)).await?.is_some() {
                return Err(Error::Uncertain);
            }
        }
        if self.head(Some(self.version)).await?.is_some() {
            return Err(Error::Uncertain);
        }
        Ok(())
    }
}
