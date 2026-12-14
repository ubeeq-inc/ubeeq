#![allow(dead_code)]

use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use ubeeq_integration_contracts::*;
use ubeeq_integration_runtime::*;

pub struct TestHarness {
    pub store: Arc<InMemoryPersistenceStore>,
    pub authority: Arc<InMemoryAuthority>,
    pub secrets: Arc<LocalAesSecretVault>,
    pub media: Arc<InMemoryMediaStore>,
    pub http: Arc<MockOutboundHttpPort>,
    pub clock: Arc<DeterministicClock>,
    pub telemetry: Arc<InMemoryTelemetry>,
    pub registry: Arc<ProviderRegistry>,
    pub service: IntegrationService,
    pub mock_provider: Arc<ScriptedProvider>,
}

#[derive(Default)]
pub struct ScriptedProviderState {
    pub next_execute_outcomes: Vec<StepOutcome>,
    pub next_reconcile_outcomes: Vec<StepOutcome>,
    pub next_snapshot_pages: Vec<InventorySnapshotPage>,
    pub next_import_outcomes: Vec<StepOutcome>,
    pub execute_calls: usize,
    pub reconcile_calls: usize,
    pub snapshot_calls: usize,
    pub import_calls: usize,
    pub exchange_calls: usize,
    pub imported_items: Vec<InventoryItemId>,
    pub captured_instance_urls: Vec<Option<String>>,
    pub captured_snapshot_cursors: Vec<Option<String>>,
    pub captured_execute_checkpoints: Vec<Option<StepCheckpoint>>,
    pub next_exchange_grant: Option<EstablishedGrant>,
    pub next_exchange_error: Option<IntegrationError>,
    pub next_refresh_grant: Option<RefreshedGrant>,
    pub next_hint_only: bool,
    pub strict_secret: bool,
    pub webhook_secret: Vec<u8>,
}

pub struct ScriptedProvider {
    pub descriptor: ProviderDescriptor,
    pub state: Mutex<ScriptedProviderState>,
}

impl ScriptedProvider {
    pub fn new(slug: TargetProviderSlug) -> Self {
        let mut scope_req = BTreeMap::new();
        scope_req.insert("publish".to_string(), vec!["write".to_string()]);
        scope_req.insert("draft".to_string(), vec!["write".to_string()]);
        scope_req.insert("handoff".to_string(), vec!["upload".to_string()]);
        scope_req.insert(
            "organization_publish".to_string(),
            vec!["w_org".to_string()],
        );
        Self {
            descriptor: ProviderDescriptor {
                provider: slug,
                provider_id: slug.provider_id(),
                display_name: slug.display_name(),
                priority: slug.priority(),
                supported_operations: TaggedOperationName::ALL.to_vec(),
                registration_modes: vec![
                    RegistrationMode::ManagedUbeeqApp,
                    RegistrationMode::CreatorOwnApp,
                    RegistrationMode::PersonalKey,
                    RegistrationMode::BotToken,
                ],
                accepted_media: vec!["video/mp4".to_string(), "image/png".to_string()],
                limits: ProviderLimits {
                    max_file_bytes: 10 * 1024 * 1024,
                    max_items_per_batch: 20,
                    max_caption_chars: Some(2000),
                    requests_per_minute: 60,
                },
                audiences: vec![
                    VisibilityLevel::Private,
                    VisibilityLevel::Unlisted,
                    VisibilityLevel::Organization,
                    VisibilityLevel::Public,
                ],
                default_visibility: VisibilityLevel::Private,
                scope_requirements: scope_req,
                retry_guarantees: RetryGuarantees {
                    supports_provider_idempotency_key: true,
                    respects_retry_after: true,
                    max_safe_attempts: 3,
                    supports_cooperative_cancel_boundaries: true,
                },
                reconciliation_strategy: ReconciliationStrategy::ByProviderIdempotencyKey,
                allowed_hosts: vec![".example.invalid".to_string(), "api.vimeo.com".to_string()],
                supports_custom_instance_url: true,
            },
            state: Mutex::new(ScriptedProviderState {
                webhook_secret: b"whsec_test_123".to_vec(),
                ..Default::default()
            }),
        }
    }

    pub fn push_execute(&self, outcome: StepOutcome) {
        self.state
            .lock()
            .unwrap()
            .next_execute_outcomes
            .push(outcome);
    }

    pub fn push_reconcile(&self, outcome: StepOutcome) {
        self.state
            .lock()
            .unwrap()
            .next_reconcile_outcomes
            .push(outcome);
    }

    pub fn execute_calls(&self) -> usize {
        self.state.lock().unwrap().execute_calls
    }

    pub fn reconcile_calls(&self) -> usize {
        self.state.lock().unwrap().reconcile_calls
    }

    pub fn push_snapshot_page(&self, page: InventorySnapshotPage) {
        self.state.lock().unwrap().next_snapshot_pages.push(page);
    }

    pub fn push_import_outcome(&self, outcome: StepOutcome) {
        self.state
            .lock()
            .unwrap()
            .next_import_outcomes
            .push(outcome);
    }

    pub fn import_calls(&self) -> usize {
        self.state.lock().unwrap().import_calls
    }

    pub fn imported_items(&self) -> Vec<InventoryItemId> {
        self.state.lock().unwrap().imported_items.clone()
    }

    pub fn exchange_calls(&self) -> usize {
        self.state.lock().unwrap().exchange_calls
    }
}

impl IntegrationProvider for ScriptedProvider {
    fn descriptor(&self) -> &ProviderDescriptor {
        &self.descriptor
    }
    fn connection(&self) -> Option<&dyn ConnectionAdapter> {
        Some(self)
    }
    fn inventory(&self) -> Option<&dyn InventoryAdapter> {
        Some(self)
    }
    fn publication(&self) -> Option<&dyn PublicationAdapter> {
        Some(self)
    }
    fn events(&self) -> Option<&dyn EventAdapter> {
        Some(self)
    }
}

impl ConnectionAdapter for ScriptedProvider {
    fn start_authorization<'a>(
        &'a self,
        ctx: &'a ConnectionSetupContext<'a>,
        req: &'a StartAuthRequest,
    ) -> BoxFuture<'a, Result<AuthorizationStartOutput, IntegrationError>> {
        Box::pin(async move {
            Ok(AuthorizationStartOutput {
                authorization_url: format!(
                    "https://auth.example.invalid/authorize?state={}&challenge={}&cb={}",
                    req.state_token, req.code_challenge, ctx.callback_url
                ),
                issuer: "https://auth.example.invalid".to_string(),
                oauth1_request_token_secret: None,
                expires_in_seconds: 600,
            })
        })
    }

    fn exchange_callback<'a>(
        &'a self,
        ctx: &'a ConnectionSetupContext<'a>,
        _req: &'a CallbackExchangeInput,
    ) -> BoxFuture<'a, Result<EstablishedGrant, IntegrationError>> {
        Box::pin(async move {
            let mut guard = self.state.lock().unwrap();
            guard.exchange_calls += 1;
            guard.captured_instance_urls.push(ctx.instance_url.clone());
            if let Some(err) = guard.next_exchange_error.take() {
                return Err(err);
            }
            Ok(guard
                .next_exchange_grant
                .clone()
                .unwrap_or(EstablishedGrant {
                    issuer: "https://auth.example.invalid".to_string(),
                    installation_id: Some("inst_1".to_string()),
                    remote_subject_id: "sub_user_1".to_string(),
                    remote_handle: Some("@creator1".to_string()),
                    granted_scopes: vec![
                        "write".to_string(),
                        "upload".to_string(),
                        "w_org".to_string(),
                    ],
                    access_token: Some("tok_access_1".to_string()),
                    refresh_token: Some("tok_refresh_1".to_string()),
                    token_secret: None,
                    api_key: None,
                    expires_at: None,
                }))
        })
    }

    fn verify_direct_credential<'a>(
        &'a self,
        _ctx: &'a ConnectionSetupContext<'a>,
        req: &'a DirectCredentialInput,
    ) -> BoxFuture<'a, Result<EstablishedGrant, IntegrationError>> {
        Box::pin(async move {
            Ok(EstablishedGrant {
                issuer: "https://direct.example.invalid".to_string(),
                installation_id: Some("inst_1".to_string()),
                remote_subject_id: "sub_direct_1".to_string(),
                remote_handle: Some("@direct1".to_string()),
                granted_scopes: if req.requested_scopes.is_empty() {
                    vec![
                        "write".to_string(),
                        "upload".to_string(),
                        "w_org".to_string(),
                    ]
                } else {
                    req.requested_scopes.clone()
                },
                access_token: Some(req.credential_secret.clone()),
                refresh_token: None,
                token_secret: None,
                api_key: Some(req.credential_secret.clone()),
                expires_at: None,
            })
        })
    }

    fn refresh_grant<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<RefreshedGrant, IntegrationError>> {
        Box::pin(async move {
            let guard = self.state.lock().unwrap();
            Ok(guard.next_refresh_grant.clone().unwrap_or(RefreshedGrant {
                granted_scopes: vec!["write".to_string()],
                access_token: Some("tok_access_refreshed".to_string()),
                refresh_token: Some("tok_refresh_2".to_string()),
                expires_at: None,
            }))
        })
    }

    fn inspect_connection<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<ConnectionInspection, IntegrationError>> {
        Box::pin(async move {
            Ok(ConnectionInspection {
                health: ConnectionHealth::Healthy,
                remote_subject_id: "sub_user_1".to_string(),
                remote_handle: Some("@creator1".to_string()),
                granted_scopes: vec!["write".to_string()],
            })
        })
    }

    fn revoke_grant<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<RevocationOutcome, IntegrationError>> {
        Box::pin(async move {
            Ok(RevocationOutcome {
                remote_revoked: true,
                detail: "Revoked".to_string(),
            })
        })
    }

    fn list_destinations<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
        _cursor: Option<&'a str>,
        _limit: u32,
    ) -> BoxFuture<'a, Result<DestinationPage, IntegrationError>> {
        Box::pin(async move {
            Ok(DestinationPage {
                items: vec![DestinationSummary {
                    id: DestinationId::try_new("dst_1").unwrap(),
                    kind: "channel".to_string(),
                    label: "Main Channel".to_string(),
                    audiences: vec![VisibilityLevel::Private, VisibilityLevel::Organization],
                    supported_operations: vec!["publish".to_string(), "draft".to_string()],
                    requires_org_approval: false,
                }],
                next_cursor: None,
            })
        })
    }
}

impl PublicationAdapter for ScriptedProvider {
    fn execute_step<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
        _op: &'a TaggedOperationRequest,
        checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome> {
        Box::pin(async move {
            let mut guard = self.state.lock().unwrap();
            guard.execute_calls += 1;
            guard.captured_execute_checkpoints.push(checkpoint.cloned());
            if !guard.next_execute_outcomes.is_empty() {
                guard.next_execute_outcomes.remove(0)
            } else {
                StepOutcome::CompletedWithReceipt {
                    receipt: ExecutionReceiptDraft {
                        remote_id: "rem_default".to_string(),
                        remote_version: Some("v1".to_string()),
                        observed_remote_state: RemoteState::Private,
                        observed_visibility: VisibilityLevel::Private,
                        verified_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
                        disposition: ReceiptDisposition::Succeeded,
                        provenance: BTreeMap::new(),
                    },
                }
            }
        })
    }

    fn reconcile_step<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
        _op: &'a TaggedOperationRequest,
        _hint: Option<&'a ReconciliationHint>,
        _checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome> {
        Box::pin(async move {
            let mut guard = self.state.lock().unwrap();
            guard.reconcile_calls += 1;
            if !guard.next_reconcile_outcomes.is_empty() {
                guard.next_reconcile_outcomes.remove(0)
            } else {
                StepOutcome::CompletedWithReceipt {
                    receipt: ExecutionReceiptDraft {
                        remote_id: "rem_reconciled".to_string(),
                        remote_version: Some("v1".to_string()),
                        observed_remote_state: RemoteState::Private,
                        observed_visibility: VisibilityLevel::Private,
                        verified_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
                        disposition: ReceiptDisposition::Succeeded,
                        provenance: BTreeMap::new(),
                    },
                }
            }
        })
    }
}

impl InventoryAdapter for ScriptedProvider {
    fn snapshot_page<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
        req: &'a InventoryPageRequest,
    ) -> BoxFuture<'a, Result<InventorySnapshotPage, IntegrationError>> {
        Box::pin(async move {
            let mut guard = self.state.lock().unwrap();
            guard.snapshot_calls += 1;
            guard.captured_snapshot_cursors.push(req.cursor.clone());
            if !guard.next_snapshot_pages.is_empty() {
                Ok(guard.next_snapshot_pages.remove(0))
            } else {
                Ok(InventorySnapshotPage {
                    items: vec![DiscoveredInventoryItem {
                        remote_id: "rem_photo_1".to_string(),
                        remote_owner: "owner_1".to_string(),
                        object_kind: "photo".to_string(),
                        parent_remote_id: None,
                        title: "Photo 1".to_string(),
                        remote_revision: "rev_1".to_string(),
                        suggested_import_mode: ImportMode::ApprovedSourceCopy,
                        tombstoned: false,
                        metadata: [("mimeType".to_string(), serde_json::json!("image/png"))]
                            .into_iter()
                            .collect(),
                    }],
                    next_cursor: None,
                    watermark_at: None,
                })
            }
        })
    }

    fn import_item<'a>(
        &'a self,
        _ctx: &'a AuthorizedStepContext<'a>,
        item: &'a ImportItemSelection,
        mode: ImportMode,
        media_sink: &'a mut dyn QuarantineMediaSink,
    ) -> BoxFuture<'a, StepOutcome> {
        Box::pin(async move {
            let scripted = {
                let mut guard = self.state.lock().unwrap();
                guard.import_calls += 1;
                guard.imported_items.push(item.item_id.clone());
                if !guard.next_import_outcomes.is_empty() {
                    Some(guard.next_import_outcomes.remove(0))
                } else {
                    None
                }
            };
            if let Some(outcome) = scripted {
                return outcome;
            }
            let mut provenance = BTreeMap::new();
            if mode == ImportMode::ApprovedSourceCopy {
                let bytes = format!("imported:{}", item.item_id.as_str()).into_bytes();
                let sha = ubeeq_integration_runtime::crypto::sha256_hex(&bytes);
                if let Err(err) = media_sink.write_chunk(&bytes).await {
                    return StepOutcome::TerminalFailure {
                        error: err,
                        observed_remote_state: None,
                    };
                }
                match media_sink.finalize_quarantine("image/png").await {
                    Ok(qref) => {
                        provenance.insert("quarantineRef".to_string(), serde_json::json!(qref));
                        provenance.insert("sha256".to_string(), serde_json::json!(sha));
                        provenance.insert("sizeBytes".to_string(), serde_json::json!(bytes.len()));
                        provenance.insert("mimeType".to_string(), serde_json::json!("image/png"));
                        provenance.insert("scanStatus".to_string(), serde_json::json!("clean"));
                    }
                    Err(err) => {
                        return StepOutcome::TerminalFailure {
                            error: err,
                            observed_remote_state: None,
                        };
                    }
                }
            }
            StepOutcome::CompletedWithReceipt {
                receipt: ExecutionReceiptDraft {
                    remote_id: format!("rem_{}", item.item_id.as_str()),
                    remote_version: Some(item.remote_revision.clone()),
                    observed_remote_state: RemoteState::Private,
                    observed_visibility: VisibilityLevel::Private,
                    verified_at: IsoTimestamp::try_new("2026-12-14T00:00:00Z").unwrap(),
                    disposition: ReceiptDisposition::Succeeded,
                    provenance,
                },
            }
        })
    }
}

impl EventAdapter for ScriptedProvider {
    fn verify_challenge(&self, query: &WebhookChallengeQuery) -> Result<String, IntegrationError> {
        query.params.get("challenge").cloned().ok_or_else(|| {
            IntegrationError::bad_request(
                "MISSING_CHALLENGE",
                "Missing challenge param",
                RequestId::try_new("req_wh").unwrap(),
            )
        })
    }

    fn verify_and_parse_webhook(
        &self,
        raw_bytes: &[u8],
        headers: &BTreeMap<String, String>,
        installation_secret: &[u8],
    ) -> Result<WebhookVerificationResult, IntegrationError> {
        let req_id = RequestId::try_new("req_wh").unwrap();
        let guard = self.state.lock().unwrap();
        if guard.next_hint_only {
            return Ok(WebhookVerificationResult::HintRequiresAuthenticatedRead {
                delivery_id: headers.get("x-delivery-id").cloned(),
                remote_id: Some("rem_1".to_string()),
                test_mode: headers.get("x-test-mode").is_some_and(|v| v == "true"),
            });
        }
        let secret = if installation_secret.is_empty() && !guard.strict_secret {
            guard.webhook_secret.as_slice()
        } else {
            installation_secret
        };
        let sig_hex = headers.get("x-signature").ok_or_else(|| {
            IntegrationError::unauthorized(
                "WEBHOOK_SIGNATURE_INVALID",
                "Missing signature",
                req_id.clone(),
            )
        })?;
        let sig_bytes = hex_decode(sig_hex).ok_or_else(|| {
            IntegrationError::unauthorized(
                "WEBHOOK_SIGNATURE_INVALID",
                "Invalid hex sig",
                req_id.clone(),
            )
        })?;
        if !ubeeq_integration_runtime::verify_hmac_sha256(secret, raw_bytes, &sig_bytes) {
            return Err(IntegrationError::unauthorized(
                "WEBHOOK_SIGNATURE_INVALID",
                "HMAC mismatch",
                req_id,
            ));
        }
        let val: serde_json::Value = serde_json::from_slice(raw_bytes)
            .map_err(|_| IntegrationError::bad_request("INVALID_INPUT", "Invalid JSON", req_id))?;
        let parse_one = |item: &serde_json::Value| NormalizedProviderEvent {
            delivery_id: item
                .get("deliveryId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            event_type: item
                .get("eventType")
                .and_then(|v| v.as_str())
                .unwrap_or("updated")
                .to_string(),
            remote_id: item
                .get("remoteId")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            remote_version: item
                .get("remoteVersion")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            observed_remote_state: item
                .get("observedRemoteState")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            provider_revision: item.get("providerRevision").and_then(|v| v.as_u64()),
            occurred_at: IsoTimestamp::try_new("2026-12-14T00:05:00Z").unwrap(),
            test_mode: item
                .get("testMode")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            payload: BTreeMap::new(),
        };
        let events = if let Some(arr) = val.get("events").and_then(|v| v.as_array()) {
            arr.iter().map(parse_one).collect()
        } else {
            vec![parse_one(&val)]
        };
        Ok(WebhookVerificationResult::VerifiedEvents(events))
    }

    fn is_echo_of_receipt(
        &self,
        event: &NormalizedProviderEvent,
        known_receipt: &ReceiptDetail,
    ) -> bool {
        event.remote_id.as_deref() == Some(known_receipt.remote_id.as_str())
            && event.remote_version == known_receipt.remote_version
            && event.observed_remote_state == Some(known_receipt.observed_remote_state)
    }
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn make_capability(
    product: ProductCode,
    slug: TargetProviderSlug,
    discovery: bool,
    challenges: bool,
    org_approval_default: bool,
    requires_paid_own_app: bool,
) -> ProviderCapabilitySummary {
    let ops = TaggedOperationName::ALL
        .iter()
        .map(|op| ProviderOperationCapability {
            operation: NonEmptyString::try_new(op.as_str()).unwrap(),
            enabled: true,
            customer_enabled: true,
            operator_visible: true,
            status: OutcomeStatus::FixturePass,
            policy_gates: vec![],
            reason_code: None,
            preserved_existing_behavior: Some(true),
        })
        .collect();
    ProviderCapabilitySummary {
        provider_id: ProviderId::try_new(slug.provider_id()).unwrap(),
        provider: slug,
        display_name: slug.display_name().to_string(),
        priority: slug.priority(),
        product_code: product.into_manifest_code(),
        fit: FitRating::High,
        availability: AvailabilityState::Available,
        owner_model: OwnerModel::Creator,
        registration_modes: vec![
            RegistrationMode::ManagedUbeeqApp,
            RegistrationMode::CreatorOwnApp,
            RegistrationMode::PersonalKey,
            RegistrationMode::BotToken,
        ],
        plan_eligibility: PlanEligibility {
            eligible: true,
            requires_paid_plan_for_own_app: requires_paid_own_app,
            minimum_plan_code: None,
        },
        feature_gates: ProviderFeatureGates {
            discovery,
            challenges,
            organizations: product == ProductCode::Bp,
            organization_approval_gate_default: org_approval_default,
            linkedin_organization_publishing: product == ProductCode::Bp,
            adult_assurance_required: product == ProductCode::Nf,
        },
        limits: ProviderLimits {
            max_file_bytes: 10 * 1024 * 1024,
            max_items_per_batch: 20,
            max_caption_chars: Some(2000),
            requests_per_minute: 60,
        },
        accepted_media: vec!["video/mp4".to_string(), "image/png".to_string()],
        audiences: vec![
            VisibilityLevel::Private,
            VisibilityLevel::Unlisted,
            VisibilityLevel::Organization,
            VisibilityLevel::Public,
        ],
        readiness: ProviderReadiness::Ready,
        reason_codes: vec![],
        operations: ops,
        operator_diagnostics: Some(OperatorDiagnostics {
            manifest_id: "man_1".to_string(),
            policy_id: "pol_1".to_string(),
            exception_ids: vec![],
            blocking_reasons: vec![],
            configured_redirect_uri: Some("https://api.example.invalid/oauth/callback".to_string()),
        }),
    }
}

pub fn make_actor_ctx(
    product: ProductCode,
    tenant: &str,
    cell: &str,
    creator: &str,
    actor: &str,
) -> ActorContext {
    ActorContext {
        scope: ScopeKey::new(
            product,
            TenantId::try_new(tenant).unwrap(),
            CellId::try_new(cell).unwrap(),
        ),
        creator_id: CreatorId::try_new(creator).unwrap(),
        actor_id: ActorId::try_new(actor).unwrap(),
        actor_roles: vec!["owner".to_string()],
        organization_id: None,
        is_operator: false,
        request_id: RequestId::try_new("req_test_1").unwrap(),
    }
}

pub fn default_authority(
    cap: ProviderCapabilitySummary,
    own_app_entitled: bool,
    billing_independent: bool,
) -> AuthoritySnapshot {
    AuthoritySnapshot {
        actor_allowed_manage: true,
        actor_allowed_view: true,
        creator_active: true,
        active_holds: vec![],
        plan_code: Some("pro".to_string()),
        own_app_entitled,
        billing_independent,
        capability_summary: Some(cap),
        quota_remaining: Some(100),
        monthly_budget_ok: true,
        regional_policy_ok: true,
    }
}

pub fn make_harness(slug: TargetProviderSlug) -> TestHarness {
    let store = Arc::new(InMemoryPersistenceStore::new());
    let authority = Arc::new(InMemoryAuthority::new());
    let secrets = Arc::new(LocalAesSecretVault::from_passphrase(
        "k1",
        "vault-master-key-v1",
    ));
    let media = Arc::new(InMemoryMediaStore::new());
    let http = Arc::new(MockOutboundHttpPort::new());
    let clock = Arc::new(DeterministicClock::from_rfc3339("2026-12-14T00:00:00Z"));
    let telemetry = Arc::new(InMemoryTelemetry::new());
    let mock_provider = Arc::new(ScriptedProvider::new(slug));

    let mut reg = ProviderRegistry::new();
    reg.register(Arc::clone(&mock_provider) as Arc<dyn IntegrationProvider>);
    if slug != TargetProviderSlug::TikTok {
        reg.register(Arc::new(ScriptedProvider::new(TargetProviderSlug::TikTok)));
    }
    let registry = Arc::new(reg);

    for product in [
        ProductCode::Ub,
        ProductCode::Es,
        ProductCode::Nf,
        ProductCode::Bp,
    ] {
        secrets.register_managed_app(
            product,
            slug,
            ManagedAppCredentials {
                issuer: "https://auth.example.invalid".to_string(),
                client_id: format!("managed_cid_{}", product.as_str()),
                client_secret: format!("managed_sec_{}", product.as_str()),
                callback_url: format!(
                    "https://api.example.invalid/oauth/integrations/{}/callback",
                    slug.as_str()
                ),
            },
        );
    }

    let service = IntegrationService::new(
        Arc::clone(&registry),
        Arc::clone(&authority) as Arc<dyn HostAuthorityPort>,
        Arc::clone(&secrets) as Arc<dyn HostSecretPort>,
        Arc::clone(&store) as Arc<dyn HostPersistencePort>,
        Arc::clone(&media) as Arc<dyn HostMediaPort>,
        Arc::clone(&http) as Arc<dyn OutboundHttpPort>,
        Arc::clone(&clock) as Arc<dyn ClockPort>,
        Arc::clone(&telemetry) as Arc<dyn TelemetryPort>,
        "https://api.example.invalid",
    );

    TestHarness {
        store,
        authority,
        secrets,
        media,
        http,
        clock,
        telemetry,
        registry,
        service,
        mock_provider,
    }
}

pub fn sample_publish_op(
    slug: TargetProviderSlug,
    con_id: &ConnectionId,
) -> TaggedOperationRequest {
    serde_json::from_value(json!({
        "schemaVersion": "1",
        "operation": "publish",
        "provider": slug.as_str(),
        "connectionId": con_id.as_str(),
        "destinationId": "dst_1",
        "workId": "work_1",
        "workRevision": "1",
        "assets": [{"id": "asset_1", "version": "1", "role": "video"}],
        "visibility": "private",
        "notify": false,
        "subscriberEmail": false,
        "metadata": {"title": "Sample"}
    }))
    .unwrap()
}
