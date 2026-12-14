use crate::crypto::sha256_hex;
use crate::ports::{AuthorizedAssetMeta, HostMediaPort, MediaScanStatus, StagedMediaReceipt};
use crate::records::ScopeKey;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use ubeeq_integration_contracts::{
    AssetId, BoxFuture, CreatorId, IntegrationError, IsoTimestamp, NonEmptyString, ProviderLimits,
    QuarantineMediaSink, QuarantineMediaSource, RequestId, StepOutcome,
};

#[derive(Debug, Clone)]
pub struct QuarantineImportInput {
    pub expected_sha256: Option<String>,
    pub expected_mime: String,
    pub rights_attested: bool,
    pub max_bytes: u64,
    pub ttl_seconds: u64,
    pub chunks: Vec<Vec<u8>>,
    pub scan_status: MediaScanStatus,
}

/// Stages inbound media bytes into private quarantine via `HostMediaPort`, verifying
/// size, digest, MIME, rights attestation, and scan status. Cleans up immediately on failure.
pub async fn verify_and_stage_import(
    media_port: &dyn HostMediaPort,
    scope: &ScopeKey,
    creator_id: &CreatorId,
    input: &QuarantineImportInput,
    now_iso: IsoTimestamp,
    request_id: &RequestId,
) -> Result<StagedMediaReceipt, IntegrationError> {
    if !input.rights_attested {
        return Err(IntegrationError::forbidden(
            "MEDIA_RIGHTS_MISSING",
            "Source import requires attested rights",
            request_id.clone(),
        ));
    }

    let mut writer = media_port
        .open_quarantine_sink(
            scope,
            creator_id,
            &input.expected_mime,
            input.max_bytes,
            input.ttl_seconds,
        )
        .await?;

    let mut total_bytes = 0u64;
    let mut all_bytes = Vec::new();
    for chunk in &input.chunks {
        total_bytes = total_bytes.saturating_add(chunk.len() as u64);
        if total_bytes > input.max_bytes {
            let _ = writer.abort_quarantine().await;
            return Err(IntegrationError::bad_request(
                "PAYLOAD_TOO_LARGE",
                "Imported media exceeded max_bytes limit",
                request_id.clone(),
            ));
        }
        if let Err(err) = writer.write_chunk(chunk).await {
            let _ = writer.abort_quarantine().await;
            return Err(err);
        }
        all_bytes.extend_from_slice(chunk);
    }

    let actual_sha256 = sha256_hex(&all_bytes);
    if let Some(expected) = &input.expected_sha256
        && expected != &actual_sha256
    {
        let _ = writer.abort_quarantine().await;
        return Err(IntegrationError::unprocessable_entity(
            "MEDIA_DIGEST_MISMATCH",
            "Quarantined media digest mismatch",
            request_id.clone(),
        ));
    }

    let qref = match writer.finalize_quarantine(&input.expected_mime).await {
        Ok(r) => r,
        Err(err) => {
            let _ = writer.abort_quarantine().await;
            return Err(err);
        }
    };

    if input.scan_status != MediaScanStatus::Clean {
        let _ = media_port.cleanup_quarantine(scope, &qref).await;
        return Err(IntegrationError::unprocessable_entity(
            "MEDIA_POLICY_VIOLATION",
            format!("Quarantined media failed scan ({:?})", input.scan_status),
            request_id.clone(),
        ));
    }

    Ok(StagedMediaReceipt {
        quarantine_ref: NonEmptyString::try_new(qref).expect("non-empty qref"),
        sha256: actual_sha256,
        size_bytes: total_bytes,
        mime_type: input.expected_mime.clone(),
        scan_status: input.scan_status,
        expires_at: now_iso,
    })
}

/// Checks outbound media policy before transfer. Blocks minting public URLs for private originals.
pub fn authorize_outbound_media(
    asset: &AuthorizedAssetMeta,
    limits: &ProviderLimits,
    accepted_media: &[String],
    requires_public_fetch_url: bool,
) -> Result<(), Box<StepOutcome>> {
    if asset.scan_status != MediaScanStatus::Clean {
        return Err(Box::new(StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("MEDIA_SCAN_NOT_CLEAN").expect("literal"),
            message: format!(
                "Asset '{}' scan status is {:?}",
                asset.asset_id, asset.scan_status
            ),
            remediation: Some("Wait for clean media scan".to_string()),
        }));
    }
    if asset.size_bytes > limits.max_file_bytes {
        return Err(Box::new(StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("MEDIA_SIZE_LIMIT_EXCEEDED").expect("literal"),
            message: format!(
                "Asset '{}' ({} bytes) exceeds limit {}",
                asset.asset_id, asset.size_bytes, limits.max_file_bytes
            ),
            remediation: Some("Use a compliant derivative".to_string()),
        }));
    }
    if !accepted_media.is_empty() && !accepted_media.iter().any(|m| m == &asset.mime_type) {
        return Err(Box::new(StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("MEDIA_MIME_UNSUPPORTED").expect("literal"),
            message: format!("MIME '{}' is not accepted", asset.mime_type),
            remediation: None,
        }));
    }
    if requires_public_fetch_url && asset.is_private_original {
        return Err(Box::new(StepOutcome::PolicyBlocked {
            reason_code: NonEmptyString::try_new("PRIVATE_ORIGINAL_PUBLIC_URL_FORBIDDEN")
                .expect("literal"),
            message: "Refusing to mint public delivery URL for a private original asset"
                .to_string(),
            remediation: Some("Use streaming transfer or approved derivative".to_string()),
        }));
    }
    Ok(())
}

#[derive(Clone)]
struct StoredAsset {
    scope: ScopeKey,
    meta: AuthorizedAssetMeta,
    bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct QuarantineRecord {
    pub scope: ScopeKey,
    pub creator_id: CreatorId,
    pub expected_mime: String,
    pub bytes: Vec<u8>,
    pub finalized: bool,
    pub cleaned_up: bool,
}

#[derive(Default)]
struct MediaStoreState {
    assets: BTreeMap<(String, String), StoredAsset>,
    quarantines: BTreeMap<String, QuarantineRecord>,
    seq: u64,
}

#[derive(Clone)]
pub struct InMemoryMediaStore {
    state: Arc<RwLock<MediaStoreState>>,
}

impl Default for InMemoryMediaStore {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryMediaStore {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(MediaStoreState::default())),
        }
    }

    pub fn put_asset(&self, scope: ScopeKey, meta: AuthorizedAssetMeta, bytes: Vec<u8>) {
        let mut guard = self.state.write().expect("media lock");
        guard.assets.insert(
            (
                meta.asset_id.as_str().to_string(),
                meta.version.as_str().to_string(),
            ),
            StoredAsset { scope, meta, bytes },
        );
    }

    pub fn quarantine_record(&self, qref: &str) -> Option<QuarantineRecord> {
        let guard = self.state.read().expect("media lock");
        guard.quarantines.get(qref).cloned()
    }

    pub fn active_quarantine_count(&self) -> usize {
        let guard = self.state.read().expect("media lock");
        guard.quarantines.values().filter(|q| !q.cleaned_up).count()
    }
}

struct InMemoryReader {
    bytes: Vec<u8>,
    mime_type: String,
    sha256: String,
}

impl QuarantineMediaSource for InMemoryReader {
    fn size_bytes(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn mime_type(&self) -> &str {
        &self.mime_type
    }
    fn sha256(&self) -> &str {
        &self.sha256
    }
    fn read_chunk<'a>(
        &'a mut self,
        offset: u64,
        max_len: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, IntegrationError>> {
        Box::pin(async move {
            let start = (offset as usize).min(self.bytes.len());
            let end = start.saturating_add(max_len).min(self.bytes.len());
            Ok(self.bytes[start..end].to_vec())
        })
    }
}

struct InMemoryWriter {
    store: std::sync::Arc<RwLock<MediaStoreState>>,
    qref: String,
    max_bytes: u64,
    buffer: Vec<u8>,
}

impl QuarantineMediaSink for InMemoryWriter {
    fn write_chunk<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            if (self.buffer.len() as u64).saturating_add(bytes.len() as u64) > self.max_bytes {
                return Err(IntegrationError::bad_request(
                    "PAYLOAD_TOO_LARGE",
                    "Quarantine write exceeded max_bytes",
                    RequestId::try_new("req_media").expect("literal"),
                ));
            }
            self.buffer.extend_from_slice(bytes);
            Ok(())
        })
    }

    fn finalize_quarantine<'a>(
        &'a mut self,
        expected_mime: &'a str,
    ) -> BoxFuture<'a, Result<String, IntegrationError>> {
        Box::pin(async move {
            let mut guard = self.store.write().expect("media lock");
            if let Some(rec) = guard.quarantines.get_mut(&self.qref) {
                rec.expected_mime = expected_mime.to_string();
                rec.bytes = std::mem::take(&mut self.buffer);
                rec.finalized = true;
            }
            Ok(self.qref.clone())
        })
    }

    fn abort_quarantine<'a>(&'a mut self) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            self.buffer.clear();
            let mut guard = self.store.write().expect("media lock");
            if let Some(rec) = guard.quarantines.get_mut(&self.qref) {
                rec.bytes.clear();
                rec.cleaned_up = true;
            }
            Ok(())
        })
    }
}

impl HostMediaPort for InMemoryMediaStore {
    fn open_read_stream<'a>(
        &'a self,
        scope: &'a ScopeKey,
        asset_id: &'a AssetId,
        version: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Box<dyn QuarantineMediaSource>, IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_media").expect("literal");
            let guard = self.state.read().expect("media lock");
            let asset = guard
                .assets
                .get(&(asset_id.as_str().to_string(), version.to_string()))
                .ok_or_else(|| {
                    IntegrationError::not_found(
                        "ASSET_NOT_FOUND",
                        "Asset not found in media store",
                        req_id.clone(),
                    )
                })?;
            if asset.scope != *scope {
                return Err(IntegrationError::forbidden(
                    "CROSS_TENANT_ACCESS_FORBIDDEN",
                    "Asset belongs to another scope",
                    req_id,
                ));
            }
            if asset.meta.size_bytes > max_bytes || (asset.bytes.len() as u64) > max_bytes {
                return Err(IntegrationError::bad_request(
                    "PAYLOAD_TOO_LARGE",
                    "Asset exceeds stream max_bytes",
                    req_id,
                ));
            }
            let sha = asset
                .meta
                .sha256
                .clone()
                .unwrap_or_else(|| sha256_hex(&asset.bytes));
            Ok(Box::new(InMemoryReader {
                bytes: asset.bytes.clone(),
                mime_type: asset.meta.mime_type.clone(),
                sha256: sha,
            }) as Box<dyn QuarantineMediaSource>)
        })
    }

    fn open_quarantine_sink<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        expected_mime: &'a str,
        max_bytes: u64,
        _ttl_seconds: u64,
    ) -> BoxFuture<'a, Result<Box<dyn QuarantineMediaSink>, IntegrationError>> {
        Box::pin(async move {
            let mut guard = self.state.write().expect("media lock");
            guard.seq += 1;
            let qref = format!(
                "qref:{}:{}:{}",
                scope.cell_id.as_str(),
                scope.tenant_id.as_str(),
                guard.seq
            );
            guard.quarantines.insert(
                qref.clone(),
                QuarantineRecord {
                    scope: scope.clone(),
                    creator_id: creator_id.clone(),
                    expected_mime: expected_mime.to_string(),
                    bytes: Vec::new(),
                    finalized: false,
                    cleaned_up: false,
                },
            );
            Ok(Box::new(InMemoryWriter {
                store: Arc::clone(&self.state),
                qref,
                max_bytes,
                buffer: Vec::new(),
            }) as Box<dyn QuarantineMediaSink>)
        })
    }

    fn mint_scoped_derivative_url<'a>(
        &'a self,
        scope: &'a ScopeKey,
        asset_id: &'a AssetId,
        version: &'a str,
        ttl_seconds: u64,
    ) -> BoxFuture<'a, Result<String, IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_media").expect("literal");
            let guard = self.state.read().expect("media lock");
            let asset = guard
                .assets
                .get(&(asset_id.as_str().to_string(), version.to_string()))
                .ok_or_else(|| {
                    IntegrationError::not_found(
                        "ASSET_NOT_FOUND",
                        "Asset not found",
                        req_id.clone(),
                    )
                })?;
            if asset.scope != *scope {
                return Err(IntegrationError::forbidden(
                    "CROSS_TENANT_ACCESS_FORBIDDEN",
                    "Asset belongs to another scope",
                    req_id,
                ));
            }
            if asset.meta.is_private_original {
                return Err(IntegrationError::forbidden(
                    "PRIVATE_ORIGINAL_PUBLIC_URL_FORBIDDEN",
                    "Refusing to mint public URL for private original asset",
                    req_id,
                ));
            }
            Ok(format!(
                "https://media.example.invalid/derivatives/{}/{}?ttl={}",
                asset_id.as_str(),
                version,
                ttl_seconds
            ))
        })
    }

    fn cleanup_quarantine<'a>(
        &'a self,
        scope: &'a ScopeKey,
        quarantine_ref: &'a str,
    ) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_media").expect("literal");
            let mut guard = self.state.write().expect("media lock");
            if let Some(rec) = guard.quarantines.get_mut(quarantine_ref) {
                if rec.scope != *scope {
                    return Err(IntegrationError::forbidden(
                        "CROSS_TENANT_ACCESS_FORBIDDEN",
                        "Quarantine object belongs to another scope",
                        req_id,
                    ));
                }
                rec.bytes.clear();
                rec.cleaned_up = true;
            }
            Ok(())
        })
    }
}
