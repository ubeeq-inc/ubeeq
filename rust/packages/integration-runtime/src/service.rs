use crate::crypto::{
    canonical_json_sha256, compute_pkce_s256_challenge, generate_pkce_verifier,
    generate_random_token_b64url, sha256_hex,
};
use crate::network::{AllowedHostPolicy, AuthorizedHttpBridge, validate_outbound_url};
use crate::policy::{
    evaluate_bp_brand_safety_policy, evaluate_execution_authority,
    evaluate_nf_adult_assurance_policy, evaluate_registration_policy,
    evaluate_shared_connection_change, verify_consent_callback_binding,
};
use crate::ports::{
    ActorContext, AuthoritySnapshot, ClockPort, HostAuthorityPort, HostMediaPort,
    HostPersistencePort, HostSecretPort, OutboundHttpPort, PersistenceWrite, SecretPayload,
    SecurityAlertKind, TelemetryPort, WriteCondition,
};
use crate::records::{
    ActivityEventRecord, ApplicationRecord, AttemptOutboxLease, BoundApprovalRecord,
    ConnectionGrantRecord, ConsentAttemptRecord, IdempotencyRecord, IntegrationAccountSummary,
    IntegrationJobSummary, IntentAndApproval, InventorySnapshotRecord, JobFilter, JobPayloadKind,
    OperationIntentRecord, OutboxEntry, PreviewRecord, ReceiptAndEventInbox,
    RegistrationAuthorizationBinding, ScopeKey, SharedCreatorBinding,
};
use crate::state_machine::transition_job_state;
use crate::worker::{
    WebhookIngestResult, WorkerContext, add_seconds_to_iso, dispatch_outbox_tick, ingest_webhook,
    iso_gt, iso_le_expiry, job_detail_from_record, reconcile_uncertain_job,
    reconcile_uncertain_job_with_idempotency, scan_and_run_due_jobs,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use ubeeq_integration_contracts::{
    ActivityEventListResponse, ActivityEventSummary, ApplicationDeletionResult, ApplicationId,
    ApplicationListResponse, ApplicationSummary, ApprovalId, ApprovalRecord, ApprovePreviewRequest,
    AuthorizedStepContext, CallbackExchangeInput, ConnectionAuthorizationChallenge,
    ConnectionDetail, ConnectionHealth, ConnectionId, ConnectionListResponse,
    ConnectionRemediation, ConnectionSetupContext, ConnectionSummary, CreateApplicationRequest,
    CreateConnectionRequest, CreatorId, DestinationListResponse, DirectCredentialInput,
    DisconnectResult, EventId, ImportInventoryItemsRequest, IntegrationError, IntegrationProvider,
    InventoryId, InventoryItemListResponse, InventoryItemSummary, InventorySnapshotListResponse,
    InventorySnapshotSummary, JobAcceptedResponse, JobControlRequest, JobDetail, JobId,
    JobListResponse, JobState, LabelString, LocalReturnPath, NonEmptyString, OperationId,
    OperationListResponse, OperationSubmissionResponse, PreviewDetail, PreviewId, PriorityTier,
    ProductCode, ProviderCatalogResponse, ProviderDetailResponse, ProviderLimits,
    ReauthorizeConnectionRequest, ReceiptDetail, ReceiptId, RegistrationMode, RemoteState,
    RequestId, RotateApplicationRequest, StartAuthRequest, StartInventorySnapshotRequest,
    SubmitOperationRequest, TaggedOperationRequest, TargetProviderSlug, UpdateApplicationRequest,
    UpdateConnectionRequest, VisibilityLevel, WebhookChallengeQuery, WebhookIngressAck, WorkId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceResponse<T> {
    pub status: u16,
    pub etag: Option<String>,
    pub location: Option<String>,
    pub cache_control_no_store: bool,
    pub retry_after_seconds: Option<u64>,
    pub body: T,
}

pub type ServiceResult<T> = Result<ServiceResponse<T>, IntegrationError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum CreateConnectionOutcome {
    Verified201(ConnectionSummary),
    Challenge202(ConnectionAuthorizationChallenge),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthCallbackInput {
    pub state: String,
    pub code: Option<String>,
    pub oauth_verifier: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthCallbackRedirect {
    pub location: LocalReturnPath,
    pub connection_id: Option<ConnectionId>,
}

#[derive(Default)]
pub struct ProviderRegistry {
    providers: BTreeMap<TargetProviderSlug, Arc<dyn IntegrationProvider>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, provider: Arc<dyn IntegrationProvider>) {
        let slug = provider.descriptor().provider;
        self.providers.insert(slug, provider);
    }

    pub fn get(&self, slug: TargetProviderSlug) -> Option<&Arc<dyn IntegrationProvider>> {
        self.providers.get(&slug)
    }
}

pub struct IntegrationService {
    pub registry: Arc<ProviderRegistry>,
    pub authority: Arc<dyn HostAuthorityPort>,
    pub secrets: Arc<dyn HostSecretPort>,
    pub persistence: Arc<dyn HostPersistencePort>,
    pub media: Arc<dyn HostMediaPort>,
    pub http: Arc<dyn OutboundHttpPort>,
    pub clock: Arc<dyn ClockPort>,
    pub telemetry: Arc<dyn TelemetryPort>,
    pub public_callback_base_url: String,
    pub allow_http_local_test: bool,
}

impl IntegrationService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        registry: Arc<ProviderRegistry>,
        authority: Arc<dyn HostAuthorityPort>,
        secrets: Arc<dyn HostSecretPort>,
        persistence: Arc<dyn HostPersistencePort>,
        media: Arc<dyn HostMediaPort>,
        http: Arc<dyn OutboundHttpPort>,
        clock: Arc<dyn ClockPort>,
        telemetry: Arc<dyn TelemetryPort>,
        public_callback_base_url: impl Into<String>,
    ) -> Self {
        Self {
            registry,
            authority,
            secrets,
            persistence,
            media,
            http,
            clock,
            telemetry,
            public_callback_base_url: public_callback_base_url.into(),
            allow_http_local_test: false,
        }
    }

    pub fn with_local_test_http(mut self, allow: bool) -> Self {
        self.allow_http_local_test = allow;
        self
    }

    fn worker_ctx(&self) -> WorkerContext<'_> {
        WorkerContext {
            registry: &self.registry,
            authority: self.authority.as_ref(),
            secrets: self.secrets.as_ref(),
            persistence: self.persistence.as_ref(),
            media: self.media.as_ref(),
            http: Arc::clone(&self.http),
            clock: self.clock.as_ref(),
            telemetry: self.telemetry.as_ref(),
            allow_http_local_test: self.allow_http_local_test,
            crash_probe: None,
        }
    }

    fn format_etag(revision: u64) -> String {
        format!("\"rev:{revision}\"")
    }

    fn parse_if_match(if_match: &str, request_id: &RequestId) -> Result<u64, IntegrationError> {
        let trimmed = if_match.trim();
        if trimmed.is_empty() {
            return Err(IntegrationError::bad_request(
                "MISSING_IF_MATCH",
                "If-Match header is required",
                request_id.clone(),
            ));
        }
        let unweak = trimmed.strip_prefix("W/").unwrap_or(trimmed).trim();
        let inner = unweak
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(unweak);
        let num_str = inner.strip_prefix("rev:").unwrap_or(inner);
        num_str.parse::<u64>().map_err(|_| {
            IntegrationError::bad_request(
                "INVALID_IF_MATCH",
                format!("Malformed If-Match revision '{if_match}'"),
                request_id.clone(),
            )
        })
    }

    fn validate_idempotency_key<'a>(
        key: &'a str,
        request_id: &RequestId,
    ) -> Result<&'a str, IntegrationError> {
        let trimmed = key.trim();
        if trimmed.is_empty() || key.len() > 256 {
            return Err(IntegrationError::bad_request(
                "INVALID_IDEMPOTENCY_KEY",
                "Idempotency-Key must be 1..=256 characters",
                request_id.clone(),
            ));
        }
        Ok(key)
    }

    fn request_digest<B: Serialize>(
        method: &str,
        route_key: &str,
        ctx: &ActorContext,
        body: &B,
        request_id: &RequestId,
    ) -> Result<String, IntegrationError> {
        let body_val = serde_json::to_value(body).map_err(|e| {
            IntegrationError::bad_request("INVALID_INPUT", e.to_string(), request_id.clone())
        })?;
        let envelope = json!({
            "method": method,
            "route": route_key,
            "creatorId": ctx.creator_id.as_str(),
            "body": body_val,
        });
        let hex = canonical_json_sha256(&envelope)
            .map_err(|e| IntegrationError::bad_request(e.code, e.message, request_id.clone()))?;
        Ok(format!("sha256:{hex}"))
    }

    async fn check_idempotency<T: DeserializeOwned>(
        &self,
        ctx: &ActorContext,
        provider: TargetProviderSlug,
        route_key: &str,
        idempotency_key: &str,
        request_digest: &str,
    ) -> Result<Option<ServiceResponse<T>>, IntegrationError> {
        let Some(existing) = self
            .persistence
            .get_idempotency(
                &ctx.scope,
                &ctx.creator_id,
                &ctx.actor_id,
                route_key,
                idempotency_key,
            )
            .await?
        else {
            return Ok(None);
        };

        let now = self.clock.now_iso();
        if iso_le_expiry(existing.expires_at.as_str(), now.as_str()) {
            return Ok(None);
        }

        if existing.request_digest != request_digest {
            return Err(IntegrationError::conflict(
                "IDEMPOTENCY_KEY_CONFLICT",
                "Idempotency-Key already used with a different request payload",
                ctx.request_id.clone(),
                None,
            ));
        }

        // Recheck live authority before replaying stored idempotent response!
        let auth = self.authority.check_actor_authority(ctx, provider).await?;
        if !auth.creator_active || !auth.actor_allowed_manage {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor authority revoked before idempotent replay",
                ctx.request_id.clone(),
            ));
        }

        let body: T = serde_json::from_value(existing.response_body_json).map_err(|e| {
            IntegrationError::service_unavailable(
                "IDEMPOTENCY_DECODE_ERROR",
                e.to_string(),
                ctx.request_id.clone(),
            )
        })?;
        Ok(Some(ServiceResponse {
            status: existing.response_status,
            etag: existing.response_headers.get("ETag").cloned(),
            location: existing.response_headers.get("Location").cloned(),
            cache_control_no_store: existing
                .response_headers
                .get("Cache-Control")
                .is_some_and(|v| v == "no-store"),
            retry_after_seconds: None,
            body,
        }))
    }

    fn build_idempotency_record<T: Serialize>(
        &self,
        ctx: &ActorContext,
        route_key: &str,
        idempotency_key: &str,
        request_digest: String,
        resp: &ServiceResponse<T>,
    ) -> Result<IdempotencyRecord, IntegrationError> {
        let now = self.clock.now_iso();
        let mut headers = BTreeMap::new();
        if let Some(etag) = &resp.etag {
            headers.insert("ETag".to_string(), etag.clone());
        }
        if let Some(loc) = &resp.location {
            headers.insert("Location".to_string(), loc.clone());
        }
        if resp.cache_control_no_store {
            headers.insert("Cache-Control".to_string(), "no-store".to_string());
        }
        let body_json = serde_json::to_value(&resp.body).map_err(|e| {
            IntegrationError::service_unavailable(
                "SERIALIZE_ERROR",
                e.to_string(),
                ctx.request_id.clone(),
            )
        })?;
        Ok(IdempotencyRecord {
            scope: ctx.scope.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            route_key: route_key.to_string(),
            idempotency_key: idempotency_key.to_string(),
            request_digest,
            response_status: resp.status,
            response_headers: headers,
            response_body_json: body_json,
            created_at: now.clone(),
            expires_at: add_seconds_to_iso(now.as_str(), 86_400),
        })
    }

    fn app_summary(app: &ApplicationRecord, bound_count: u64) -> ApplicationSummary {
        ApplicationSummary {
            id: app.id.clone(),
            provider: app.provider,
            label: app.label.clone(),
            registration_mode: app.registration_mode,
            version: app.version,
            callback_url: app.callback_url.clone(),
            bound_connection_count: bound_count,
            created_at: app.created_at.clone(),
            updated_at: app.updated_at.clone(),
        }
    }

    fn connection_summary(conn: &ConnectionGrantRecord) -> ConnectionSummary {
        ConnectionSummary {
            id: conn.id.clone(),
            provider: conn.provider,
            registration_mode: conn.registration_mode,
            health: conn.health,
            remote_subject_id: conn.remote_subject_id.clone(),
            remote_handle: conn.remote_handle.clone(),
            granted_scopes: conn.granted_scopes.clone(),
            revision: conn.revision,
            last_verified_at: conn.last_verified_at.clone(),
            updated_at: conn.updated_at.clone(),
        }
    }

    fn connection_detail(conn: &ConnectionGrantRecord) -> ConnectionDetail {
        let mut remediation = Vec::new();
        match conn.health {
            ConnectionHealth::Disconnected | ConnectionHealth::Blocked => {
                remediation.push(ConnectionRemediation::Reconnect);
            }
            ConnectionHealth::Degraded => {
                if conn.cooldown_until.is_some() {
                    remediation.push(ConnectionRemediation::WaitForCooldown);
                } else {
                    remediation.push(ConnectionRemediation::RetrySync);
                }
            }
            ConnectionHealth::Healthy | ConnectionHealth::Unknown => {}
        }
        let shared_count = (conn.active_creator_ids().len() as u64).max(1);
        ConnectionDetail {
            connection: Self::connection_summary(conn),
            application_id: conn.application_id.clone(),
            shared_creator_count: shared_count,
            remediation,
        }
    }

    fn build_host_policy_for(
        &self,
        provider: TargetProviderSlug,
        instance_url: Option<&str>,
    ) -> Result<AllowedHostPolicy, IntegrationError> {
        let adapter = self.registry.get(provider).ok_or_else(|| {
            IntegrationError::not_found(
                "PROVIDER_NOT_FOUND",
                format!("Provider '{provider}' not registered"),
                RequestId::try_new("req_pol").expect("literal"),
            )
        })?;
        let desc = adapter.descriptor();
        let mut hosts = desc.allowed_hosts.clone();
        if desc.supports_custom_instance_url
            && let Some(raw) = instance_url
        {
            let parsed = url::Url::parse(raw).map_err(|e| {
                IntegrationError::bad_request(
                    "INVALID_URL",
                    format!("Malformed instanceUrl: {e}"),
                    RequestId::try_new("req_pol").expect("literal"),
                )
            })?;
            if let Some(h) = parsed.host_str() {
                hosts.push(h.to_string());
            }
        }
        let policy = AllowedHostPolicy {
            allowed_hosts: hosts,
            allow_http_local_test: self.allow_http_local_test,
            allowed_test_ports: if self.allow_http_local_test {
                vec![8080, 8443, 3000, 9000]
            } else {
                Vec::new()
            },
        };
        if let Some(raw) = instance_url {
            validate_outbound_url(raw, &policy).map_err(|e| {
                IntegrationError::bad_request(
                    "INVALID_URL",
                    e.to_string(),
                    RequestId::try_new("req_pol").expect("literal"),
                )
            })?;
        }
        Ok(policy)
    }

    async fn require_view_authority(
        &self,
        ctx: &ActorContext,
        provider: TargetProviderSlug,
    ) -> Result<(), IntegrationError> {
        let auth = self.authority.check_actor_authority(ctx, provider).await?;
        if !auth.creator_active || !auth.actor_allowed_view {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks view authority",
                ctx.request_id.clone(),
            ));
        }
        Ok(())
    }

    async fn require_manage_authority(
        &self,
        ctx: &ActorContext,
        provider: TargetProviderSlug,
    ) -> Result<AuthoritySnapshot, IntegrationError> {
        let auth = self.authority.check_actor_authority(ctx, provider).await?;
        if !auth.creator_active || !auth.actor_allowed_manage {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks management authority",
                ctx.request_id.clone(),
            ));
        }
        Ok(auth)
    }

    async fn require_list_view_authority(
        &self,
        ctx: &ActorContext,
        explicit_provider: Option<TargetProviderSlug>,
        item_providers: &[TargetProviderSlug],
    ) -> Result<(), IntegrationError> {
        if let Some(p) = explicit_provider {
            return self.require_view_authority(ctx, p).await;
        }
        let mut seen = Vec::new();
        for &p in item_providers {
            if !seen.contains(&p) {
                seen.push(p);
                self.require_view_authority(ctx, p).await?;
            }
        }
        if seen.is_empty() {
            let caps = self.authority.list_provider_capabilities(ctx).await?;
            let providers_to_check: Vec<TargetProviderSlug> = if caps.is_empty() {
                TargetProviderSlug::ALL.to_vec()
            } else {
                caps.into_iter().map(|c| c.provider).collect()
            };
            let mut any_ok = false;
            let mut last_err = None;
            for provider in providers_to_check {
                match self.authority.check_actor_authority(ctx, provider).await {
                    Ok(auth) => {
                        if !auth.creator_active || !auth.actor_allowed_view {
                            return Err(IntegrationError::forbidden(
                                "AUTHORITY_REVOKED",
                                "Actor lacks view authority",
                                ctx.request_id.clone(),
                            ));
                        }
                        any_ok = true;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            if !any_ok {
                return Err(last_err.unwrap_or_else(|| {
                    IntegrationError::forbidden(
                        "AUTHORITY_DENIED",
                        "Actor lacks view authority",
                        ctx.request_id.clone(),
                    )
                }));
            }
        }
        Ok(())
    }

    // ========================================================================
    // Providers
    // ========================================================================

    pub async fn list_providers(
        &self,
        ctx: &ActorContext,
        priority: Option<PriorityTier>,
        include_diagnostics: bool,
    ) -> ServiceResult<ProviderCatalogResponse> {
        let mut providers = self.authority.list_provider_capabilities(ctx).await?;
        if let Some(p) = priority {
            providers.retain(|item| item.priority == p);
        }
        for item in &mut providers {
            if !(include_diagnostics && ctx.is_operator) {
                item.operator_diagnostics = None;
            }
        }
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ProviderCatalogResponse {
                product_code: ctx.scope.product_code.into_manifest_code(),
                providers,
            },
        })
    }

    pub async fn get_provider(
        &self,
        ctx: &ActorContext,
        provider: TargetProviderSlug,
        include_diagnostics: bool,
    ) -> ServiceResult<ProviderDetailResponse> {
        let catalog = self.authority.list_provider_capabilities(ctx).await?;
        let mut found = catalog
            .into_iter()
            .find(|p| p.provider == provider)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    format!("Provider '{provider}' not found in product manifest"),
                    ctx.request_id.clone(),
                )
            })?;
        if !(include_diagnostics && ctx.is_operator) {
            found.operator_diagnostics = None;
        }
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ProviderDetailResponse { provider: found },
        })
    }

    // ========================================================================
    // Applications
    // ========================================================================

    pub async fn list_applications(
        &self,
        ctx: &ActorContext,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<ApplicationListResponse> {
        let page = self
            .persistence
            .list_applications(&ctx.scope, &ctx.creator_id, cursor, limit.unwrap_or(50))
            .await?;
        let providers: Vec<TargetProviderSlug> = page.items.iter().map(|a| a.provider).collect();
        self.require_list_view_authority(ctx, None, &providers)
            .await?;
        let mut items = Vec::with_capacity(page.items.len());
        for app in &page.items {
            let bound = self
                .persistence
                .count_bound_connections(&ctx.scope, &app.id)
                .await?;
            items.push(Self::app_summary(app, bound));
        }
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: ApplicationListResponse {
                items,
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn create_application(
        &self,
        ctx: &ActorContext,
        idempotency_key: &str,
        req: CreateApplicationRequest,
    ) -> ServiceResult<ApplicationSummary> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let route_key = "POST:/applications";
        let digest = Self::request_digest("POST", route_key, ctx, &req, &ctx.request_id)?;
        if let Some(cached) = self
            .check_idempotency::<ApplicationSummary>(
                ctx,
                req.provider,
                route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, req.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Capability manifest unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            req.registration_mode,
            &ctx.request_id,
        )?;

        if req.registration_mode == RegistrationMode::ManagedUbeeqApp {
            return Err(IntegrationError::unprocessable_entity(
                "UNSUPPORTED_REGISTRATION_MODE",
                "Managed app cannot be registered via creator applications endpoint",
                ctx.request_id.clone(),
            ));
        }

        let _ = self.build_host_policy_for(req.provider, req.instance_url.as_deref())?;

        let app_id =
            ApplicationId::try_new(format!("app_{}", self.clock.new_uuid_v4())).expect("app_id");
        let secret_json = serde_json::to_vec(&SecretPayload {
            client_id: Some(req.client_id.as_str().to_string()),
            client_secret: Some(req.client_secret.as_str().to_string()),
            ..Default::default()
        })
        .expect("secret json");
        let secret_ref = self
            .secrets
            .put_secret(&ctx.scope, app_id.as_str(), "app_credentials", &secret_json)
            .await?;

        let now = self.clock.now_iso();
        let callback_url = format!(
            "{}/oauth/integrations/{}/callback",
            self.public_callback_base_url.trim_end_matches('/'),
            req.provider.as_str()
        );
        let record = ApplicationRecord {
            scope: ctx.scope.clone(),
            id: app_id.clone(),
            creator_id: ctx.creator_id.clone(),
            provider: req.provider,
            label: req.label.as_str().to_string(),
            registration_mode: req.registration_mode,
            instance_url: req.instance_url,
            version: 1,
            callback_url,
            secret_ref,
            revision: 1,
            created_at: now.clone(),
            updated_at: now,
            deleted_at: None,
        };
        let summary = Self::app_summary(&record, 0);
        let resp = ServiceResponse {
            status: 201,
            etag: Some(Self::format_etag(record.revision)),
            location: Some(format!(
                "/v1/creators/{}/integrations/applications/{}",
                ctx.creator_id.as_str(),
                app_id.as_str()
            )),
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: summary,
        };
        let idem_rec = self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::Application(record),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    pub async fn get_application(
        &self,
        ctx: &ActorContext,
        app_id: &ApplicationId,
    ) -> ServiceResult<ApplicationSummary> {
        let app = self
            .persistence
            .get_application(&ctx.scope, app_id)
            .await?
            .filter(|a| a.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Application not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, app.provider).await?;
        let bound = self
            .persistence
            .count_bound_connections(&ctx.scope, &app.id)
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(app.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: Self::app_summary(&app, bound),
        })
    }

    pub async fn update_application(
        &self,
        ctx: &ActorContext,
        app_id: &ApplicationId,
        idempotency_key: &str,
        if_match: &str,
        req: UpdateApplicationRequest,
    ) -> ServiceResult<ApplicationSummary> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("PATCH:/applications/{}", app_id.as_str());
        let digest = Self::request_digest("PATCH", &route_key, ctx, &req, &ctx.request_id)?;

        let mut app = self
            .persistence
            .get_application(&ctx.scope, app_id)
            .await?
            .filter(|a| a.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Application not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<ApplicationSummary>(
                ctx,
                app.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        if app.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, app.provider)
            .await?;
        if !auth.creator_active || !auth.actor_allowed_manage {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks management authority",
                ctx.request_id.clone(),
            ));
        }

        let prev_rev = app.revision;
        app.label = req.label.as_str().to_string();
        app.revision += 1;
        app.updated_at = self.clock.now_iso();
        let bound = self
            .persistence
            .count_bound_connections(&ctx.scope, &app.id)
            .await?;
        let resp = ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(app.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: Self::app_summary(&app, bound),
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::Application(app),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    pub async fn rotate_application(
        &self,
        ctx: &ActorContext,
        app_id: &ApplicationId,
        idempotency_key: &str,
        if_match: &str,
        req: RotateApplicationRequest,
    ) -> ServiceResult<ApplicationSummary> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/applications/{}/rotate", app_id.as_str());
        let digest = Self::request_digest("POST", &route_key, ctx, &req, &ctx.request_id)?;

        let mut app = self
            .persistence
            .get_application(&ctx.scope, app_id)
            .await?
            .filter(|a| a.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Application not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<ApplicationSummary>(
                ctx,
                app.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        if app.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, app.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Capability unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            app.registration_mode,
            &ctx.request_id,
        )?;

        let old_ref = app.secret_ref.clone();
        let old_raw = self.secrets.get_secret(&ctx.scope, &old_ref).await?;
        let mut old_payload: SecretPayload = serde_json::from_slice(&old_raw).map_err(|e| {
            IntegrationError::service_unavailable(
                "SECRET_DECODE_FAILED",
                format!("Corrupt application secret payload: {e}"),
                ctx.request_id.clone(),
            )
        })?;
        if let Some(new_cid) = req.client_id {
            old_payload.client_id = Some(new_cid.as_str().to_string());
        }
        old_payload.client_secret = Some(req.client_secret.as_str().to_string());
        let new_raw = serde_json::to_vec(&old_payload).expect("secret json");
        let new_ref = self
            .secrets
            .put_secret(&ctx.scope, app.id.as_str(), "app_credentials", &new_raw)
            .await?;

        let prev_rev = app.revision;
        app.secret_ref = new_ref.clone();
        app.version += 1;
        app.revision += 1;
        app.updated_at = self.clock.now_iso();
        let bound = self
            .persistence
            .count_bound_connections(&ctx.scope, &app.id)
            .await?;
        let resp = ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(app.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: Self::app_summary(&app, bound),
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        if let Err(err) = self
            .persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::Application(app),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await
        {
            let _ = self.secrets.revoke_secret(&ctx.scope, &new_ref).await;
            return Err(err);
        }
        let _ = self.secrets.revoke_secret(&ctx.scope, &old_ref).await;
        Ok(resp)
    }

    pub async fn delete_application(
        &self,
        ctx: &ActorContext,
        app_id: &ApplicationId,
        idempotency_key: &str,
        if_match: &str,
    ) -> ServiceResult<ApplicationDeletionResult> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("DELETE:/applications/{}", app_id.as_str());
        let digest = Self::request_digest("DELETE", &route_key, ctx, &json!({}), &ctx.request_id)?;

        let mut app = self
            .persistence
            .get_application(&ctx.scope, app_id)
            .await?
            .filter(|a| a.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Application not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<ApplicationDeletionResult>(
                ctx,
                app.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        self.require_manage_authority(ctx, app.provider).await?;
        if app.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let bound = self
            .persistence
            .count_bound_connections(&ctx.scope, &app.id)
            .await?;
        if bound > 0 {
            return Err(IntegrationError::conflict(
                "APPLICATION_BOUND",
                "Cannot delete an application with active bound connections",
                ctx.request_id.clone(),
                Some("disconnect_connections".to_string()),
            ));
        }

        let old_secret_ref = app.secret_ref.clone();
        let prev_rev = app.revision;
        app.deleted_at = Some(self.clock.now_iso());
        app.updated_at = self.clock.now_iso();
        app.revision += 1;

        let resp = ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ApplicationDeletionResult {
                id: app_id.clone(),
                deleted: true,
            },
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::Application(app),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        let _ = self
            .secrets
            .revoke_secret(&ctx.scope, &old_secret_ref)
            .await;
        Ok(resp)
    }

    // ========================================================================
    // Connections & OAuth Consent
    // ========================================================================

    pub async fn list_connections(
        &self,
        ctx: &ActorContext,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<ConnectionListResponse> {
        let page = self
            .persistence
            .list_connections(
                &ctx.scope,
                &ctx.creator_id,
                provider,
                cursor,
                limit.unwrap_or(50),
            )
            .await?;
        let providers: Vec<TargetProviderSlug> = page.items.iter().map(|c| c.provider).collect();
        self.require_list_view_authority(ctx, provider, &providers)
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ConnectionListResponse {
                items: page.items.iter().map(Self::connection_summary).collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn create_connection(
        &self,
        ctx: &ActorContext,
        idempotency_key: &str,
        req: CreateConnectionRequest,
    ) -> ServiceResult<CreateConnectionOutcome> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let route_key = "POST:/connections";
        let digest = Self::request_digest("POST", route_key, ctx, &req, &ctx.request_id)?;
        if let Some(cached) = self
            .check_idempotency::<CreateConnectionOutcome>(
                ctx,
                req.provider,
                route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, req.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Provider capability summary unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            req.registration_mode,
            &ctx.request_id,
        )?;

        let provider_adapter = self.registry.get(req.provider).ok_or_else(|| {
            IntegrationError::not_found(
                "NOT_FOUND",
                format!("Provider '{}' is not registered", req.provider),
                ctx.request_id.clone(),
            )
        })?;
        let conn_adapter = provider_adapter.connection().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider does not implement ConnectionAdapter",
                ctx.request_id.clone(),
            )
        })?;

        let host_policy = self.build_host_policy_for(req.provider, req.instance_url.as_deref())?;
        let bridge = AuthorizedHttpBridge::new(Arc::clone(&self.http), host_policy, None);
        let callback_url = format!(
            "{}/oauth/integrations/{}/callback",
            self.public_callback_base_url.trim_end_matches('/'),
            req.provider.as_str()
        );
        let setup_ctx = ConnectionSetupContext {
            product_code: ctx.scope.product_code,
            tenant_id: ctx.scope.tenant_id.clone(),
            creator_id: ctx.creator_id.clone(),
            cell_id: ctx.scope.cell_id.clone(),
            registration_mode: req.registration_mode,
            actor_id: ctx.actor_id.clone(),
            correlation_id: ctx.request_id.clone(),
            instance_url: req.instance_url.clone(),
            callback_url: callback_url.clone(),
            http: &bridge,
        };

        let is_direct_secret_mode = matches!(
            req.registration_mode,
            RegistrationMode::PersonalKey
                | RegistrationMode::SitePassword
                | RegistrationMode::BotToken
                | RegistrationMode::IncomingWebhookUrl
        );

        if is_direct_secret_mode {
            let secret = req
                .credential_secret
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    IntegrationError::bad_request(
                        "MISSING_CREDENTIAL_SECRET",
                        "credentialSecret is required for key/token registration modes",
                        ctx.request_id.clone(),
                    )
                })?;
            let established = conn_adapter
                .verify_direct_credential(
                    &setup_ctx,
                    &DirectCredentialInput {
                        credential_secret: secret.to_string(),
                        requested_scopes: req.requested_scopes.clone(),
                    },
                )
                .await?;

            let con_id =
                ConnectionId::try_new(format!("con_{}", self.clock.new_uuid_v4())).expect("con");
            let secret_bytes = serde_json::to_vec(&SecretPayload {
                access_token: established.access_token.clone(),
                refresh_token: established.refresh_token.clone(),
                token_secret: established.token_secret.clone(),
                api_key: established
                    .api_key
                    .clone()
                    .or_else(|| Some(secret.to_string())),
                ..Default::default()
            })
            .expect("json");
            let secret_ref = self
                .secrets
                .put_secret(&ctx.scope, con_id.as_str(), "oauth_grant", &secret_bytes)
                .await?;
            let now = self.clock.now_iso();
            let conn = ConnectionGrantRecord {
                scope: ctx.scope.clone(),
                id: con_id.clone(),
                owner_creator_id: ctx.creator_id.clone(),
                provider: req.provider,
                registration_mode: req.registration_mode,
                application_id: req.application_id,
                application_version: None,
                issuer: established.issuer,
                instance_url: req.instance_url,
                installation_id: established.installation_id,
                test_mode: false,
                remote_subject_id: established.remote_subject_id,
                remote_handle: established.remote_handle,
                granted_scopes: established.granted_scopes,
                secret_ref: Some(secret_ref.clone()),
                token_expires_at: established.expires_at,
                cooldown_until: None,
                health: ConnectionHealth::Healthy,
                display_label: format!("{} connection", provider_adapter.descriptor().display_name),
                revocation_generation: 0,
                disconnected_at: None,
                refresh_lease_owner: None,
                refresh_lease_expires_at: None,
                token_revision: 1,
                creator_bindings: vec![SharedCreatorBinding {
                    creator_id: ctx.creator_id.clone(),
                    allowed_destination_ids: Vec::new(),
                    bound_at: now.clone(),
                    detached_at: None,
                }],
                last_verified_at: Some(now.clone()),
                revision: 1,
                created_at: now.clone(),
                updated_at: now.clone(),
            };
            let acct_proj = IntegrationAccountSummary {
                scope: ctx.scope.clone(),
                id: con_id.clone(),
                creator_id: ctx.creator_id.clone(),
                connector_id: req.provider,
                credential_reference: Some(secret_ref),
                health: ConnectionHealth::Healthy,
                revision: 1,
            };
            let evt = ActivityEventRecord {
                scope: ctx.scope.clone(),
                id: EventId::try_new(format!("evt_{}", self.clock.new_uuid_v4())).expect("evt"),
                connection_id: con_id.clone(),
                creator_id: ctx.creator_id.clone(),
                event_type: "connection_created".to_string(),
                summary: "Verified direct credential connection".to_string(),
                occurred_at: now,
                safe_metadata: BTreeMap::new(),
            };
            let summary = Self::connection_summary(&conn);
            let resp = ServiceResponse {
                status: 201,
                etag: Some(Self::format_etag(conn.revision)),
                location: Some(format!(
                    "/v1/creators/{}/integrations/connections/{}",
                    ctx.creator_id.as_str(),
                    con_id.as_str()
                )),
                cache_control_no_store: true,
                retry_after_seconds: None,
                body: CreateConnectionOutcome::Verified201(summary),
            };
            let idem_rec =
                self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;
            self.persistence
                .commit(vec![
                    PersistenceWrite::PutRegistration(
                        RegistrationAuthorizationBinding::ConnectionGrant(conn),
                        WriteCondition::MustNotExist,
                    ),
                    PersistenceWrite::PutAccountProjection(acct_proj, WriteCondition::MustNotExist),
                    PersistenceWrite::PutReceiptAndEvent(
                        ReceiptAndEventInbox::Activity(evt),
                        WriteCondition::MustNotExist,
                    ),
                    PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
                ])
                .await?;
            return Ok(resp);
        }

        // OAuth flow -> issue expiring single-use consent attempt
        self.issue_oauth_challenge(
            ctx,
            req.provider,
            req.registration_mode,
            req.application_id,
            req.instance_url,
            req.requested_scopes,
            req.return_path,
            None,
            0,
            route_key,
            idem_key,
            digest,
            &setup_ctx,
            conn_adapter,
        )
        .await
        .map(|resp| ServiceResponse {
            status: resp.status,
            etag: resp.etag,
            location: resp.location,
            cache_control_no_store: resp.cache_control_no_store,
            retry_after_seconds: resp.retry_after_seconds,
            body: CreateConnectionOutcome::Challenge202(resp.body),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn issue_oauth_challenge(
        &self,
        ctx: &ActorContext,
        provider: TargetProviderSlug,
        registration_mode: RegistrationMode,
        application_id: Option<ApplicationId>,
        instance_url: Option<String>,
        requested_scopes: Vec<String>,
        return_path: LocalReturnPath,
        target_connection_id: Option<ConnectionId>,
        min_revocation_generation: u64,
        route_key: &str,
        idem_key: &str,
        digest: String,
        setup_ctx: &ConnectionSetupContext<'_>,
        conn_adapter: &dyn ubeeq_integration_contracts::ConnectionAdapter,
    ) -> ServiceResult<ConnectionAuthorizationChallenge> {
        let (app_version, client_id) = match registration_mode {
            RegistrationMode::ManagedUbeeqApp => {
                let creds = self
                    .secrets
                    .resolve_managed_app_secret(&ctx.scope, provider)
                    .await?;
                (None, Some(creds.client_id))
            }
            RegistrationMode::CreatorOwnApp => {
                let app_id = application_id.as_ref().ok_or_else(|| {
                    IntegrationError::bad_request(
                        "MISSING_APPLICATION_ID",
                        "applicationId is required for creator_own_app mode",
                        ctx.request_id.clone(),
                    )
                })?;
                let app = self
                    .persistence
                    .get_application(&ctx.scope, app_id)
                    .await?
                    .filter(|a| a.creator_id == ctx.creator_id && a.provider == provider)
                    .ok_or_else(|| {
                        IntegrationError::not_found(
                            "NOT_FOUND",
                            "Application not found",
                            ctx.request_id.clone(),
                        )
                    })?;
                let raw = self.secrets.get_secret(&ctx.scope, &app.secret_ref).await?;
                let payload: SecretPayload = serde_json::from_slice(&raw).unwrap_or_default();
                (Some(app.version), payload.client_id)
            }
            _ => (None, None),
        };

        let state_token = generate_random_token_b64url(24)
            .map_err(|e| e.into_integration_error(ctx.request_id.clone()))?;
        let state_nonce_hash = sha256_hex(state_token.as_bytes());
        let pkce_verifier = generate_pkce_verifier()
            .map_err(|e| e.into_integration_error(ctx.request_id.clone()))?;
        let code_challenge = compute_pkce_s256_challenge(&pkce_verifier);

        let start_out = conn_adapter
            .start_authorization(
                setup_ctx,
                &StartAuthRequest {
                    requested_scopes: requested_scopes.clone(),
                    state_token,
                    code_challenge,
                    code_challenge_method: "S256".to_string(),
                    client_id,
                },
            )
            .await?;

        let attempt_id = ubeeq_integration_contracts::AttemptId::try_new(format!(
            "att_{}",
            self.clock.new_uuid_v4()
        ))
        .expect("attempt");
        let pkce_ref = self
            .secrets
            .put_secret(
                &ctx.scope,
                attempt_id.as_str(),
                "pkce_verifier",
                pkce_verifier.as_bytes(),
            )
            .await?;
        let oauth1_ref = if let Some(sec) = &start_out.oauth1_request_token_secret {
            Some(
                self.secrets
                    .put_secret(
                        &ctx.scope,
                        attempt_id.as_str(),
                        "oauth1_req_secret",
                        sec.as_bytes(),
                    )
                    .await?,
            )
        } else {
            None
        };

        let now = self.clock.now_iso();
        let expires_at = add_seconds_to_iso(
            now.as_str(),
            i64::try_from(start_out.expires_in_seconds.max(60)).unwrap_or(i64::MAX),
        );
        let attempt = ConsentAttemptRecord {
            scope: ctx.scope.clone(),
            attempt_id: attempt_id.clone(),
            provider,
            registration_mode,
            application_id,
            application_version: app_version,
            actor_id: ctx.actor_id.clone(),
            creator_id: ctx.creator_id.clone(),
            issuer: start_out.issuer,
            instance_url,
            exact_callback_url: setup_ctx.callback_url.clone(),
            requested_scopes: requested_scopes.clone(),
            return_path,
            state_nonce_hash,
            pkce_verifier_secret_ref: Some(pkce_ref),
            oauth1_token_secret_ref: oauth1_ref,
            target_connection_id,
            min_revocation_generation,
            expires_at: expires_at.clone(),
            claim_in_progress: false,
            consumed_at: None,
            revision: 1,
        };
        let challenge = ConnectionAuthorizationChallenge {
            attempt_id: attempt_id.clone(),
            provider,
            authorization_url: start_out.authorization_url,
            expires_at,
            scopes: requested_scopes,
        };
        let resp = ServiceResponse {
            status: 202,
            etag: None,
            location: Some(format!(
                "/v1/creators/{}/integrations/connections?attemptId={}",
                ctx.creator_id.as_str(),
                attempt_id.as_str()
            )),
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: challenge,
        };
        let idem_rec = self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::ConsentAttempt(attempt),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    /// Completes an OAuth / OAuth1 callback for a pending `ConsentAttemptRecord`.
    ///
    /// Invariant:
    /// - All local pre-exchange lookups and validation (`pkce_verifier`, `oauth1_secret`,
    ///   application/managed credentials, `effective_instance_url`, and `build_host_policy_for`)
    ///   run BEFORE `claim_in_progress = true` is committed, so local config or transient
    ///   secret-read errors never lock out a valid unexchanged OAuth attempt.
    /// - Immediately before `exchange_callback` is invoked, `claim_in_progress = true` is
    ///   committed atomically via `ExactRevision`. Once `exchange_callback` is invoked,
    ///   `claim_in_progress` stays `true` permanently on any remote/binding failure so the
    ///   single-use OAuth authorization code can never be replayed (`OAUTH_STATE_ALREADY_USED`).
    pub async fn handle_oauth_callback(
        &self,
        provider: TargetProviderSlug,
        params: OAuthCallbackInput,
    ) -> ServiceResult<OAuthCallbackRedirect> {
        let req_id =
            RequestId::try_new(format!("req_cb_{}", self.clock.new_uuid_v4())).expect("req");
        let state_hash = sha256_hex(params.state.as_bytes());
        let mut attempt = self
            .persistence
            .get_oauth_attempt_by_state_hash(provider, &state_hash)
            .await?
            .ok_or_else(|| {
                IntegrationError::unauthorized(
                    "OAUTH_STATE_INVALID",
                    "Unknown or invalid OAuth state token",
                    req_id.clone(),
                )
            })?;

        if let Some(err_str) = params.error {
            return Err(IntegrationError::forbidden(
                "OAUTH_CONSENT_DENIED",
                format!("Provider rejected authorization: {err_str}"),
                req_id,
            ));
        }

        let now = self.clock.now_iso();
        let existing_conn = if let Some(cid) = &attempt.target_connection_id {
            self.persistence.get_connection(&attempt.scope, cid).await?
        } else {
            None
        };

        let provider_adapter = self.registry.get(provider).ok_or_else(|| {
            IntegrationError::not_found("NOT_FOUND", "Provider not registered", req_id.clone())
        })?;
        let conn_adapter = provider_adapter.connection().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider missing ConnectionAdapter",
                req_id.clone(),
            )
        })?;

        // Check single-use, expiry & live actor authority BEFORE local setup and remote exchange
        if attempt.consumed_at.is_some() || attempt.claim_in_progress {
            return Err(IntegrationError::conflict(
                "OAUTH_STATE_ALREADY_USED",
                "Authorization state has already been consumed",
                req_id,
                Some("restart_connect".to_string()),
            ));
        }
        if iso_le_expiry(attempt.expires_at.as_str(), now.as_str()) {
            return Err(IntegrationError::conflict(
                "OAUTH_STATE_EXPIRED",
                "Authorization challenge has expired",
                req_id,
                Some("restart_connect".to_string()),
            ));
        }

        let cb_actor_ctx = ActorContext {
            scope: attempt.scope.clone(),
            creator_id: attempt.creator_id.clone(),
            actor_id: attempt.actor_id.clone(),
            actor_roles: vec!["owner".to_string()],
            organization_id: None,
            is_operator: false,
            request_id: req_id.clone(),
        };
        let auth = self
            .authority
            .check_actor_authority(&cb_actor_ctx, provider)
            .await?;
        if !auth.creator_active || !auth.actor_allowed_manage || !auth.active_holds.is_empty() {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks management authority to activate connection",
                req_id,
            ));
        }

        // Local pre-exchange lookups and validation BEFORE committing claim_in_progress = true
        let pkce_verifier = if let Some(r) = &attempt.pkce_verifier_secret_ref {
            let bytes = self.secrets.get_secret(&attempt.scope, r).await?;
            Some(String::from_utf8(bytes).unwrap_or_default())
        } else {
            None
        };
        let oauth1_secret = if let Some(r) = &attempt.oauth1_token_secret_ref {
            let bytes = self.secrets.get_secret(&attempt.scope, r).await?;
            Some(String::from_utf8(bytes).unwrap_or_default())
        } else {
            None
        };

        let (client_id, client_secret) = match attempt.registration_mode {
            RegistrationMode::ManagedUbeeqApp => {
                let creds = self
                    .secrets
                    .resolve_managed_app_secret(&attempt.scope, provider)
                    .await?;
                (Some(creds.client_id), Some(creds.client_secret))
            }
            RegistrationMode::CreatorOwnApp => {
                if let Some(app_id) = &attempt.application_id {
                    let app = self
                        .persistence
                        .get_application(&attempt.scope, app_id)
                        .await?
                        .ok_or_else(|| {
                            IntegrationError::not_found(
                                "NOT_FOUND",
                                "Bound application not found",
                                req_id.clone(),
                            )
                        })?;
                    let raw = self
                        .secrets
                        .get_secret(&attempt.scope, &app.secret_ref)
                        .await?;
                    let p: SecretPayload = serde_json::from_slice(&raw).map_err(|e| {
                        IntegrationError::service_unavailable(
                            "SECRET_DECODE_FAILED",
                            format!("Corrupt application secret payload: {e}"),
                            req_id.clone(),
                        )
                    })?;
                    (p.client_id, p.client_secret)
                } else {
                    (None, None)
                }
            }
            _ => (None, None),
        };

        let effective_instance_url = attempt
            .instance_url
            .clone()
            .or_else(|| existing_conn.as_ref().and_then(|c| c.instance_url.clone()));

        let host_policy =
            self.build_host_policy_for(provider, effective_instance_url.as_deref())?;

        // Atomically claim the single-use ConsentAttemptRecord immediately BEFORE calling exchange_callback
        let claim_prev_rev = attempt.revision;
        attempt.claim_in_progress = true;
        attempt.revision += 1;
        if let Err(err) = self
            .persistence
            .commit(vec![PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConsentAttempt(attempt.clone()),
                WriteCondition::ExactRevision(claim_prev_rev),
            )])
            .await
        {
            if err.code.as_str() == "STALE_REVISION" {
                return Err(IntegrationError::conflict(
                    "OAUTH_STATE_ALREADY_USED",
                    "Authorization state has already been claimed",
                    req_id,
                    Some("restart_connect".to_string()),
                ));
            }
            return Err(err);
        }

        let bridge = AuthorizedHttpBridge::new(Arc::clone(&self.http), host_policy, None);
        let setup_ctx = ConnectionSetupContext {
            product_code: attempt.scope.product_code,
            tenant_id: attempt.scope.tenant_id.clone(),
            creator_id: attempt.creator_id.clone(),
            cell_id: attempt.scope.cell_id.clone(),
            registration_mode: attempt.registration_mode,
            actor_id: attempt.actor_id.clone(),
            correlation_id: req_id.clone(),
            instance_url: effective_instance_url.clone(),
            callback_url: attempt.exact_callback_url.clone(),
            http: &bridge,
        };

        let established = conn_adapter
            .exchange_callback(
                &setup_ctx,
                &CallbackExchangeInput {
                    code: params.code,
                    oauth_verifier: params.oauth_verifier,
                    code_verifier: pkce_verifier,
                    oauth1_request_token_secret: oauth1_secret,
                    client_id,
                    client_secret,
                },
            )
            .await?;

        verify_consent_callback_binding(
            &attempt,
            existing_conn.as_ref(),
            &established,
            now.as_str(),
            &req_id,
        )?;

        let mut writes = Vec::new();
        let prev_attempt_rev = attempt.revision;
        attempt.claim_in_progress = false;
        attempt.consumed_at = Some(now.clone());
        attempt.revision += 1;
        let return_path = attempt.return_path.clone();
        writes.push(PersistenceWrite::PutRegistration(
            RegistrationAuthorizationBinding::ConsentAttempt(attempt.clone()),
            WriteCondition::ExactRevision(prev_attempt_rev),
        ));

        let secret_bytes = serde_json::to_vec(&SecretPayload {
            access_token: established.access_token,
            refresh_token: established.refresh_token,
            token_secret: established.token_secret,
            api_key: established.api_key,
            ..Default::default()
        })
        .expect("secret json");

        let mut old_secret_to_revoke: Option<crate::ports::SecretReference> = None;
        let staged_new_secret: crate::ports::SecretReference;

        let conn_id = if let Some(mut existing) = existing_conn {
            let prev_conn_rev = existing.revision;
            old_secret_to_revoke = existing.secret_ref.clone();
            let new_secret_ref = self
                .secrets
                .put_secret(
                    &attempt.scope,
                    existing.id.as_str(),
                    "oauth_grant",
                    &secret_bytes,
                )
                .await?;
            staged_new_secret = new_secret_ref.clone();
            existing.granted_scopes = established.granted_scopes;
            existing.remote_handle = established.remote_handle;
            existing.instance_url = effective_instance_url;
            existing.secret_ref = Some(new_secret_ref.clone());
            existing.token_expires_at = established.expires_at;
            existing.health = ConnectionHealth::Healthy;
            existing.token_revision += 1;
            existing.last_verified_at = Some(now.clone());
            existing.updated_at = now.clone();
            existing.revision += 1;
            let id = existing.id.clone();
            let acct_proj = IntegrationAccountSummary {
                scope: attempt.scope.clone(),
                id: id.clone(),
                creator_id: existing.owner_creator_id.clone(),
                connector_id: provider,
                credential_reference: Some(new_secret_ref),
                health: ConnectionHealth::Healthy,
                revision: existing.revision,
            };
            writes.push(PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConnectionGrant(existing),
                WriteCondition::ExactRevision(prev_conn_rev),
            ));
            writes.push(PersistenceWrite::PutAccountProjection(
                acct_proj,
                WriteCondition::Unconditional,
            ));
            id
        } else {
            let id =
                ConnectionId::try_new(format!("con_{}", self.clock.new_uuid_v4())).expect("con");
            let secret_ref = self
                .secrets
                .put_secret(&attempt.scope, id.as_str(), "oauth_grant", &secret_bytes)
                .await?;
            staged_new_secret = secret_ref.clone();
            let conn = ConnectionGrantRecord {
                scope: attempt.scope.clone(),
                id: id.clone(),
                owner_creator_id: attempt.creator_id.clone(),
                provider,
                registration_mode: attempt.registration_mode,
                application_id: attempt.application_id.clone(),
                application_version: attempt.application_version,
                issuer: established.issuer,
                instance_url: effective_instance_url,
                installation_id: established.installation_id,
                test_mode: false,
                remote_subject_id: established.remote_subject_id,
                remote_handle: established.remote_handle,
                granted_scopes: established.granted_scopes,
                secret_ref: Some(secret_ref.clone()),
                token_expires_at: established.expires_at,
                cooldown_until: None,
                health: ConnectionHealth::Healthy,
                display_label: format!("{} connection", provider_adapter.descriptor().display_name),
                revocation_generation: 0,
                disconnected_at: None,
                refresh_lease_owner: None,
                refresh_lease_expires_at: None,
                token_revision: 1,
                creator_bindings: vec![SharedCreatorBinding {
                    creator_id: attempt.creator_id.clone(),
                    allowed_destination_ids: Vec::new(),
                    bound_at: now.clone(),
                    detached_at: None,
                }],
                last_verified_at: Some(now.clone()),
                revision: 1,
                created_at: now.clone(),
                updated_at: now.clone(),
            };
            let acct_proj = IntegrationAccountSummary {
                scope: attempt.scope.clone(),
                id: id.clone(),
                creator_id: attempt.creator_id.clone(),
                connector_id: provider,
                credential_reference: Some(secret_ref),
                health: ConnectionHealth::Healthy,
                revision: 1,
            };
            writes.push(PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConnectionGrant(conn),
                WriteCondition::MustNotExist,
            ));
            writes.push(PersistenceWrite::PutAccountProjection(
                acct_proj,
                WriteCondition::MustNotExist,
            ));
            id
        };

        writes.push(PersistenceWrite::PutReceiptAndEvent(
            ReceiptAndEventInbox::Activity(ActivityEventRecord {
                scope: attempt.scope.clone(),
                id: EventId::try_new(format!("evt_{}", self.clock.new_uuid_v4())).expect("evt"),
                connection_id: conn_id.clone(),
                creator_id: attempt.creator_id.clone(),
                event_type: "oauth_connected".to_string(),
                summary: "OAuth consent bound and connection activated".to_string(),
                occurred_at: now,
                safe_metadata: BTreeMap::new(),
            }),
            WriteCondition::MustNotExist,
        ));

        if let Err(err) = self.persistence.commit(writes).await {
            let _ = self
                .secrets
                .revoke_secret(&attempt.scope, &staged_new_secret)
                .await;
            return Err(err);
        }
        if let Some(old_ref) = &old_secret_to_revoke {
            let _ = self.secrets.revoke_secret(&attempt.scope, old_ref).await;
        }
        Ok(ServiceResponse {
            status: 303,
            etag: None,
            location: Some(return_path.as_str().to_string()),
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: OAuthCallbackRedirect {
                location: return_path,
                connection_id: Some(conn_id),
            },
        })
    }

    pub async fn get_connection(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
    ) -> ServiceResult<ConnectionDetail> {
        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, conn.provider).await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(conn.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: Self::connection_detail(&conn),
        })
    }

    pub async fn update_connection(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        idempotency_key: &str,
        if_match: &str,
        req: UpdateConnectionRequest,
    ) -> ServiceResult<ConnectionDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("PATCH:/connections/{}", connection_id.as_str());
        let digest = Self::request_digest("PATCH", &route_key, ctx, &req, &ctx.request_id)?;

        let mut conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<ConnectionDetail>(
                ctx,
                conn.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        if conn.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, conn.provider)
            .await?;
        if !auth.creator_active || !auth.actor_allowed_manage {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks management authority",
                ctx.request_id.clone(),
            ));
        }

        let now = self.clock.now_iso();
        if let Some(shared_ids) = &req.shared_creator_ids {
            let mut affected = conn.active_creator_ids();
            for c in shared_ids {
                if !affected.contains(c) {
                    affected.push(c.clone());
                }
            }
            let admin_ok = self
                .authority
                .check_shared_admin_authority(&ctx.scope, &ctx.actor_id, &affected)
                .await?;
            evaluate_shared_connection_change(
                &conn.scope,
                &ctx.scope,
                shared_ids,
                admin_ok,
                &ctx.request_id,
            )?;

            for existing_binding in &mut conn.creator_bindings {
                if !shared_ids.contains(&existing_binding.creator_id)
                    && existing_binding.detached_at.is_none()
                {
                    existing_binding.detached_at = Some(now.clone());
                }
            }
            for cid in shared_ids {
                if let Some(b) = conn
                    .creator_bindings
                    .iter_mut()
                    .find(|b| b.creator_id == *cid)
                {
                    b.detached_at = None;
                } else {
                    conn.creator_bindings.push(SharedCreatorBinding {
                        creator_id: cid.clone(),
                        allowed_destination_ids: Vec::new(),
                        bound_at: now.clone(),
                        detached_at: None,
                    });
                }
            }
        }

        let prev_rev = conn.revision;
        conn.display_label = req.display_label.as_str().to_string();
        conn.updated_at = now;
        conn.revision += 1;

        let resp = ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(conn.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: Self::connection_detail(&conn),
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::ConnectionGrant(conn),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    pub async fn reauthorize_connection(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        idempotency_key: &str,
        if_match: &str,
        req: ReauthorizeConnectionRequest,
    ) -> ServiceResult<ConnectionAuthorizationChallenge> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/connections/{}/reauthorize", connection_id.as_str());
        let digest = Self::request_digest("POST", &route_key, ctx, &req, &ctx.request_id)?;

        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<ConnectionAuthorizationChallenge>(
                ctx,
                conn.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        if conn.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        if conn.disconnected_at.is_some() {
            return Err(IntegrationError::conflict(
                "CONNECTION_DISCONNECTED",
                "Cannot reauthorize a disconnected connection; create a new connection",
                ctx.request_id.clone(),
                Some("create_connection".to_string()),
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, conn.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Capability unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            conn.registration_mode,
            &ctx.request_id,
        )?;

        let adapter = self.registry.get(conn.provider).ok_or_else(|| {
            IntegrationError::not_found(
                "NOT_FOUND",
                "Provider not registered",
                ctx.request_id.clone(),
            )
        })?;
        let conn_adapter = adapter.connection().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider missing ConnectionAdapter",
                ctx.request_id.clone(),
            )
        })?;
        let host_policy =
            self.build_host_policy_for(conn.provider, conn.instance_url.as_deref())?;
        let bridge = AuthorizedHttpBridge::new(Arc::clone(&self.http), host_policy, None);
        let setup_ctx = ConnectionSetupContext {
            product_code: ctx.scope.product_code,
            tenant_id: ctx.scope.tenant_id.clone(),
            creator_id: ctx.creator_id.clone(),
            cell_id: ctx.scope.cell_id.clone(),
            registration_mode: conn.registration_mode,
            actor_id: ctx.actor_id.clone(),
            correlation_id: ctx.request_id.clone(),
            instance_url: conn.instance_url.clone(),
            callback_url: format!(
                "{}/oauth/integrations/{}/callback",
                self.public_callback_base_url.trim_end_matches('/'),
                conn.provider.as_str()
            ),
            http: &bridge,
        };

        self.issue_oauth_challenge(
            ctx,
            conn.provider,
            conn.registration_mode,
            req.application_id.or(conn.application_id),
            conn.instance_url,
            req.requested_scopes,
            req.return_path,
            Some(conn.id.clone()),
            conn.revocation_generation,
            &route_key,
            idem_key,
            digest,
            &setup_ctx,
            conn_adapter,
        )
        .await
    }

    /// Detaches a single shared creator binding without revoking the underlying grant for other creators.
    pub async fn detach_shared_creator(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        target_creator_id: &CreatorId,
        if_match: &str,
    ) -> ServiceResult<ConnectionDetail> {
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let mut conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_manage_authority(ctx, conn.provider).await?;
        if conn.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let mut affected = vec![target_creator_id.clone()];
        if !affected.contains(&ctx.creator_id) {
            affected.push(ctx.creator_id.clone());
        }
        let admin_ok = self
            .authority
            .check_shared_admin_authority(&ctx.scope, &ctx.actor_id, &affected)
            .await?;
        evaluate_shared_connection_change(
            &conn.scope,
            &ctx.scope,
            std::slice::from_ref(target_creator_id),
            admin_ok,
            &ctx.request_id,
        )?;

        let now = self.clock.now_iso();
        let mut found = false;
        for b in &mut conn.creator_bindings {
            if b.creator_id == *target_creator_id && b.detached_at.is_none() {
                b.detached_at = Some(now.clone());
                found = true;
            }
        }
        if !found {
            return Err(IntegrationError::not_found(
                "NOT_FOUND",
                "Creator binding not active on connection",
                ctx.request_id.clone(),
            ));
        }

        let prev_rev = conn.revision;
        conn.updated_at = now;
        conn.revision += 1;
        let detail = Self::connection_detail(&conn);
        self.persistence
            .commit(vec![PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConnectionGrant(conn),
                WriteCondition::ExactRevision(prev_rev),
            )])
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(detail.connection.revision)),
            location: None,
            cache_control_no_store: true,
            retry_after_seconds: None,
            body: detail,
        })
    }

    /// Serialized refresh using conditional lease & monotonic `token_revision`.
    pub async fn refresh_connection_grant(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        worker_id: &str,
    ) -> Result<ConnectionSummary, IntegrationError> {
        let now = self.clock.now_iso();
        let mut conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;

        if conn.disconnected_at.is_some() {
            return Err(IntegrationError::conflict(
                "CONNECTION_DISCONNECTED",
                "Cannot refresh disconnected connection",
                ctx.request_id.clone(),
                None,
            ));
        }
        if let Some(exp) = &conn.refresh_lease_expires_at
            && iso_gt(exp.as_str(), now.as_str())
            && conn.refresh_lease_owner.as_deref() != Some(worker_id)
        {
            return Err(IntegrationError::conflict(
                "REFRESH_IN_PROGRESS",
                "Another refresh lease is active for this connection",
                ctx.request_id.clone(),
                None,
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, conn.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Capability unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            conn.registration_mode,
            &ctx.request_id,
        )?;

        // Acquire refresh lease via ExactRevision
        let prev_rev = conn.revision;
        conn.refresh_lease_owner = Some(worker_id.to_string());
        conn.refresh_lease_expires_at = Some(add_seconds_to_iso(now.as_str(), 30));
        conn.revision += 1;
        self.persistence
            .commit(vec![PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConnectionGrant(conn.clone()),
                WriteCondition::ExactRevision(prev_rev),
            )])
            .await?;

        let provider_adapter = self.registry.get(conn.provider).ok_or_else(|| {
            IntegrationError::not_found(
                "NOT_FOUND",
                "Provider not registered",
                ctx.request_id.clone(),
            )
        })?;
        let conn_adapter = provider_adapter.connection().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider missing ConnectionAdapter",
                ctx.request_id.clone(),
            )
        })?;
        let old_secret_ref = conn.secret_ref.clone();
        let mut payload: SecretPayload = if let Some(sref) = &old_secret_ref {
            let bytes = self.secrets.get_secret(&ctx.scope, sref).await?;
            serde_json::from_slice(&bytes).map_err(|e| {
                IntegrationError::service_unavailable(
                    "SECRET_DECODE_FAILED",
                    format!("Corrupt connection secret payload: {e}"),
                    ctx.request_id.clone(),
                )
            })?
        } else {
            SecretPayload::default()
        };
        let auth_header = payload
            .access_token
            .as_deref()
            .map(|t| format!("Bearer {t}"))
            .or_else(|| payload.api_key.as_deref().map(|k| format!("Bearer {k}")));
        let host_policy =
            self.build_host_policy_for(conn.provider, conn.instance_url.as_deref())?;
        let bridge = AuthorizedHttpBridge::new(Arc::clone(&self.http), host_policy, auth_header);
        let step_ctx = AuthorizedStepContext {
            product_code: ctx.scope.product_code,
            tenant_id: ctx.scope.tenant_id.clone(),
            creator_id: ctx.creator_id.clone(),
            cell_id: ctx.scope.cell_id.clone(),
            connection_id: conn.id.clone(),
            registration_mode: conn.registration_mode,
            instance_url: conn.instance_url.clone(),
            granted_scopes: conn.granted_scopes.clone(),
            actor_id: ctx.actor_id.clone(),
            correlation_id: ctx.request_id.clone(),
            attempt: 1,
            provider_idempotency_key: format!("refresh:{}", conn.token_revision),
            cancel_requested: false,
            http: &bridge,
        };

        let refreshed = conn_adapter.refresh_grant(&step_ctx).await?;
        payload.access_token = refreshed.access_token;
        if let Some(rt) = refreshed.refresh_token {
            payload.refresh_token = Some(rt);
        }
        let new_secret_bytes = serde_json::to_vec(&payload).expect("secret json");

        let new_ref = self
            .secrets
            .put_secret(
                &ctx.scope,
                conn.id.as_str(),
                "oauth_grant",
                &new_secret_bytes,
            )
            .await?;

        let lease_rev = conn.revision;
        conn.granted_scopes = refreshed.granted_scopes;
        conn.secret_ref = Some(new_ref.clone());
        conn.token_expires_at = refreshed.expires_at;
        conn.token_revision += 1;
        conn.refresh_lease_owner = None;
        conn.refresh_lease_expires_at = None;
        conn.last_verified_at = Some(self.clock.now_iso());
        conn.updated_at = self.clock.now_iso();
        conn.revision += 1;

        let summary = Self::connection_summary(&conn);
        if let Err(err) = self
            .persistence
            .commit(vec![PersistenceWrite::PutRegistration(
                RegistrationAuthorizationBinding::ConnectionGrant(conn),
                WriteCondition::ExactRevision(lease_rev),
            )])
            .await
        {
            let _ = self.secrets.revoke_secret(&ctx.scope, &new_ref).await;
            return Err(err);
        }
        if let Some(old_ref) = &old_secret_ref {
            let _ = self.secrets.revoke_secret(&ctx.scope, old_ref).await;
        }

        Ok(summary)
    }

    pub async fn disconnect_connection(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        idempotency_key: &str,
        if_match: &str,
    ) -> ServiceResult<DisconnectResult> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("DELETE:/connections/{}", connection_id.as_str());
        let digest = Self::request_digest("DELETE", &route_key, ctx, &json!({}), &ctx.request_id)?;

        let mut conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<DisconnectResult>(
                ctx,
                conn.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        self.require_manage_authority(ctx, conn.provider).await?;
        if conn.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let old_secret_ref = conn.secret_ref.clone();
        let now = self.clock.now_iso();
        let prev_rev = conn.revision;
        conn.disconnected_at = Some(now.clone());
        conn.health = ConnectionHealth::Disconnected;
        conn.revocation_generation += 1;
        conn.secret_ref = None;
        conn.updated_at = now.clone();
        conn.revision += 1;

        let rev_job_id = JobId::try_new(format!("job_{}", self.clock.new_uuid_v4())).expect("job");
        let rev_job = AttemptOutboxLease {
            scope: ctx.scope.clone(),
            job_id: rev_job_id.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            connection_id: conn.id.clone(),
            provider: conn.provider,
            operation: "revoke_grant".to_string(),
            operation_id: None,
            work_id: None,
            payload_kind: JobPayloadKind::RemoteRevocation {
                connection_id: conn.id.clone(),
            },
            state: JobState::Queued,
            remote_state: RemoteState::Unknown,
            last_outcome: None,
            attempt: 0,
            max_attempts: 3,
            fence_token: 0,
            lease_owner: None,
            lease_expires_at: None,
            next_due_at: now.clone(),
            cancellation_generation: 0,
            cancel_requested: false,
            checkpoint: None,
            encrypted_ticket_ref: None,
            last_confirmed_offset: None,
            provider_idempotency_key: None,
            has_unreconciled_submission_attempt: false,
            reconciliation_hint: None,
            receipt_id: None,
            safe_error: None,
            next_action: None,
            connection_revocation_generation: conn.revocation_generation,
            revision: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let outbox = OutboxEntry {
            scope: ctx.scope.clone(),
            outbox_id: format!("obx_{}", self.clock.new_uuid_v4()),
            job_id: rev_job_id.clone(),
            schema_version: 1,
            available_at: now.clone(),
            published_at: None,
            dispatch_attempts: 0,
            revision: 1,
        };
        let acct_proj = IntegrationAccountSummary {
            scope: ctx.scope.clone(),
            id: conn.id.clone(),
            creator_id: conn.owner_creator_id.clone(),
            connector_id: conn.provider,
            credential_reference: None,
            health: ConnectionHealth::Disconnected,
            revision: conn.revision,
        };
        let job_proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: rev_job_id.clone(),
            integration_account_id: conn.id.clone(),
            operation: "revoke_grant".to_string(),
            state: "queued".to_string(),
            revision: 1,
        };
        let evt = ActivityEventRecord {
            scope: ctx.scope.clone(),
            id: EventId::try_new(format!("evt_{}", self.clock.new_uuid_v4())).expect("evt"),
            connection_id: conn.id.clone(),
            creator_id: ctx.creator_id.clone(),
            event_type: "connection_disconnected".to_string(),
            summary: "Connection fenced locally and queued for remote revocation".to_string(),
            occurred_at: now,
            safe_metadata: BTreeMap::new(),
        };

        let result = DisconnectResult {
            connection_id: conn.id.clone(),
            fenced: true,
            revocation_job_id: Some(rev_job_id.clone()),
        };
        let resp = ServiceResponse {
            status: 202,
            etag: None,
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                rev_job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: result,
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;

        self.persistence
            .commit(vec![
                PersistenceWrite::PutRegistration(
                    RegistrationAuthorizationBinding::ConnectionGrant(conn),
                    WriteCondition::ExactRevision(prev_rev),
                ),
                PersistenceWrite::PutAccountProjection(acct_proj, WriteCondition::Unconditional),
                PersistenceWrite::PutJobAndLease(rev_job, WriteCondition::MustNotExist),
                PersistenceWrite::PutOutbox(outbox, WriteCondition::MustNotExist),
                PersistenceWrite::PutJobProjection(job_proj, WriteCondition::MustNotExist),
                PersistenceWrite::PutReceiptAndEvent(
                    ReceiptAndEventInbox::Activity(evt),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;

        if let Some(secret_ref) = &old_secret_ref {
            let _ = self.secrets.revoke_secret(&ctx.scope, secret_ref).await;
        }

        let _ = self
            .telemetry
            .notify_queue_wakeup(&ctx.scope, &rev_job_id, 1)
            .await;
        Ok(resp)
    }

    pub async fn list_connection_destinations(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<DestinationListResponse> {
        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, conn.provider).await?;
        if conn.disconnected_at.is_some() {
            return Err(IntegrationError::conflict(
                "CONNECTION_DISCONNECTED",
                "Connection is disconnected",
                ctx.request_id.clone(),
                None,
            ));
        }

        let adapter = self.registry.get(conn.provider).ok_or_else(|| {
            IntegrationError::not_found(
                "NOT_FOUND",
                "Provider not registered",
                ctx.request_id.clone(),
            )
        })?;
        let conn_adapter = adapter.connection().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider missing ConnectionAdapter",
                ctx.request_id.clone(),
            )
        })?;
        let auth_header = if let Some(sref) = &conn.secret_ref {
            let raw = self.secrets.get_secret(&ctx.scope, sref).await?;
            let p: SecretPayload = serde_json::from_slice(&raw).map_err(|e| {
                IntegrationError::service_unavailable(
                    "SECRET_DECODE_FAILED",
                    format!("Corrupt connection secret payload: {e}"),
                    ctx.request_id.clone(),
                )
            })?;
            p.access_token
                .map(|t| format!("Bearer {t}"))
                .or_else(|| p.api_key.map(|k| format!("Bearer {k}")))
        } else {
            None
        };
        let host_policy =
            self.build_host_policy_for(conn.provider, conn.instance_url.as_deref())?;
        let bridge = AuthorizedHttpBridge::new(Arc::clone(&self.http), host_policy, auth_header);
        let step_ctx = AuthorizedStepContext {
            product_code: ctx.scope.product_code,
            tenant_id: ctx.scope.tenant_id.clone(),
            creator_id: ctx.creator_id.clone(),
            cell_id: ctx.scope.cell_id.clone(),
            connection_id: conn.id.clone(),
            registration_mode: conn.registration_mode,
            instance_url: conn.instance_url.clone(),
            granted_scopes: conn.granted_scopes.clone(),
            actor_id: ctx.actor_id.clone(),
            correlation_id: ctx.request_id.clone(),
            attempt: 1,
            provider_idempotency_key: format!("dest:{}", ctx.request_id.as_str()),
            cancel_requested: false,
            http: &bridge,
        };
        let page = conn_adapter
            .list_destinations(&step_ctx, cursor, limit.unwrap_or(50))
            .await?;

        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: DestinationListResponse {
                items: page.items,
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn list_connection_activity(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<ActivityEventListResponse> {
        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, conn.provider).await?;
        let page = self
            .persistence
            .list_connection_activity(&ctx.scope, connection_id, cursor, limit.unwrap_or(50))
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ActivityEventListResponse {
                items: page
                    .items
                    .into_iter()
                    .map(|e| ActivityEventSummary {
                        id: e.id,
                        connection_id: e.connection_id,
                        event_type: e.event_type,
                        occurred_at: e.occurred_at,
                        summary: e.summary,
                    })
                    .collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    // ========================================================================
    // Inventories & Imports
    // ========================================================================

    pub async fn list_connection_inventories(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<InventorySnapshotListResponse> {
        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, conn.provider).await?;
        let page = self
            .persistence
            .list_inventories(&ctx.scope, connection_id, cursor, limit.unwrap_or(50))
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: InventorySnapshotListResponse {
                items: page
                    .items
                    .into_iter()
                    .map(|s| InventorySnapshotSummary {
                        id: s.id,
                        connection_id: s.connection_id,
                        status: s.status,
                        item_count: s.item_count,
                        created_at: s.created_at,
                    })
                    .collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn start_inventory_snapshot(
        &self,
        ctx: &ActorContext,
        connection_id: &ConnectionId,
        idempotency_key: &str,
        req: StartInventorySnapshotRequest,
    ) -> ServiceResult<JobAcceptedResponse> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        if !(1..=5000).contains(&req.max_items) {
            return Err(IntegrationError::bad_request(
                "INVALID_INPUT",
                "maxItems must be in 1..=5000",
                ctx.request_id.clone(),
            ));
        }
        let route_key = format!("POST:/connections/{}/inventories", connection_id.as_str());
        let digest = Self::request_digest("POST", &route_key, ctx, &req, &ctx.request_id)?;

        let conn = self
            .persistence
            .get_connection(&ctx.scope, connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        if let Some(cached) = self
            .check_idempotency::<JobAcceptedResponse>(
                ctx,
                conn.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }
        self.require_manage_authority(ctx, conn.provider).await?;
        if conn.disconnected_at.is_some() {
            return Err(IntegrationError::conflict(
                "CONNECTION_DISCONNECTED",
                "Cannot snapshot disconnected connection",
                ctx.request_id.clone(),
                None,
            ));
        }

        let now = self.clock.now_iso();
        let inv_id =
            InventoryId::try_new(format!("inv_{}", self.clock.new_uuid_v4())).expect("inv");
        let job_id = JobId::try_new(format!("job_{}", self.clock.new_uuid_v4())).expect("job");
        let snap = InventorySnapshotRecord {
            scope: ctx.scope.clone(),
            id: inv_id.clone(),
            connection_id: conn.id.clone(),
            creator_id: ctx.creator_id.clone(),
            destination_id: req.destination_id.clone(),
            status: JobState::Queued,
            max_items: req.max_items,
            committed_cursor: req.cursor.clone(),
            watermark_at: None,
            item_count: 0,
            revision: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let job = AttemptOutboxLease {
            scope: ctx.scope.clone(),
            job_id: job_id.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            connection_id: conn.id.clone(),
            provider: conn.provider,
            operation: "inventory_snapshot".to_string(),
            operation_id: None,
            work_id: None,
            payload_kind: JobPayloadKind::InventorySnapshot {
                inventory_id: inv_id,
                destination_id: req.destination_id,
                max_items: req.max_items,
                cursor: req.cursor,
            },
            state: JobState::Queued,
            remote_state: RemoteState::Unknown,
            last_outcome: None,
            attempt: 0,
            max_attempts: 3,
            fence_token: 0,
            lease_owner: None,
            lease_expires_at: None,
            next_due_at: now.clone(),
            cancellation_generation: 0,
            cancel_requested: false,
            checkpoint: None,
            encrypted_ticket_ref: None,
            last_confirmed_offset: None,
            provider_idempotency_key: None,
            has_unreconciled_submission_attempt: false,
            reconciliation_hint: None,
            receipt_id: None,
            safe_error: None,
            next_action: None,
            connection_revocation_generation: conn.revocation_generation,
            revision: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let outbox = OutboxEntry {
            scope: ctx.scope.clone(),
            outbox_id: format!("obx_{}", self.clock.new_uuid_v4()),
            job_id: job_id.clone(),
            schema_version: 1,
            available_at: now,
            published_at: None,
            dispatch_attempts: 0,
            revision: 1,
        };
        let job_proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: job_id.clone(),
            integration_account_id: conn.id.clone(),
            operation: "inventory_snapshot".to_string(),
            state: "queued".to_string(),
            revision: 1,
        };
        let resp = ServiceResponse {
            status: 202,
            etag: None,
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: JobAcceptedResponse {
                job_id: job_id.clone(),
                state: JobState::Queued,
                revision: 1,
            },
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutInventory(
                    crate::records::InventorySourceMapping::Snapshot(snap),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutJobAndLease(job, WriteCondition::MustNotExist),
                PersistenceWrite::PutOutbox(outbox, WriteCondition::MustNotExist),
                PersistenceWrite::PutJobProjection(job_proj, WriteCondition::MustNotExist),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;

        let _ = self
            .telemetry
            .notify_queue_wakeup(&ctx.scope, &job_id, 1)
            .await;
        Ok(resp)
    }

    pub async fn list_inventory_items(
        &self,
        ctx: &ActorContext,
        inventory_id: &InventoryId,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<InventoryItemListResponse> {
        let inv = self
            .persistence
            .get_inventory(&ctx.scope, inventory_id)
            .await?
            .filter(|i| i.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Inventory not found",
                    ctx.request_id.clone(),
                )
            })?;
        let conn = self
            .persistence
            .get_connection(&ctx.scope, &inv.connection_id)
            .await?
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, conn.provider).await?;
        let page = self
            .persistence
            .list_inventory_items(&ctx.scope, &inv.id, cursor, limit.unwrap_or(50))
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: InventoryItemListResponse {
                items: page
                    .items
                    .into_iter()
                    .map(|it| InventoryItemSummary {
                        id: it.id,
                        remote_id: it.remote_id,
                        kind: it.object_kind,
                        title: it.title,
                        remote_revision: it.remote_revision,
                        import_mode: it.import_mode,
                    })
                    .collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn import_inventory_items(
        &self,
        ctx: &ActorContext,
        idempotency_key: &str,
        req: ImportInventoryItemsRequest,
    ) -> ServiceResult<JobAcceptedResponse> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let route_key = "POST:/imports";
        let digest = Self::request_digest("POST", route_key, ctx, &req, &ctx.request_id)?;

        let inv = self
            .persistence
            .get_inventory(&ctx.scope, &req.inventory_id)
            .await?
            .filter(|i| i.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Inventory not found",
                    ctx.request_id.clone(),
                )
            })?;
        let conn = self
            .persistence
            .get_connection(&ctx.scope, &inv.connection_id)
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        if let Some(cached) = self
            .check_idempotency::<JobAcceptedResponse>(
                ctx,
                conn.provider,
                route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }
        self.require_manage_authority(ctx, conn.provider).await?;

        let now = self.clock.now_iso();
        let job_id = JobId::try_new(format!("job_{}", self.clock.new_uuid_v4())).expect("job");
        let job = AttemptOutboxLease {
            scope: ctx.scope.clone(),
            job_id: job_id.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            connection_id: conn.id.clone(),
            provider: conn.provider,
            operation: "selective_import".to_string(),
            operation_id: None,
            work_id: None,
            payload_kind: JobPayloadKind::SelectiveImport {
                inventory_id: req.inventory_id,
                items: req.items.into_vec(),
                import_mode: req.import_mode,
            },
            state: JobState::Queued,
            remote_state: RemoteState::Unknown,
            last_outcome: None,
            attempt: 0,
            max_attempts: 3,
            fence_token: 0,
            lease_owner: None,
            lease_expires_at: None,
            next_due_at: now.clone(),
            cancellation_generation: 0,
            cancel_requested: false,
            checkpoint: None,
            encrypted_ticket_ref: None,
            last_confirmed_offset: None,
            provider_idempotency_key: None,
            has_unreconciled_submission_attempt: false,
            reconciliation_hint: None,
            receipt_id: None,
            safe_error: None,
            next_action: None,
            connection_revocation_generation: conn.revocation_generation,
            revision: 1,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let outbox = OutboxEntry {
            scope: ctx.scope.clone(),
            outbox_id: format!("obx_{}", self.clock.new_uuid_v4()),
            job_id: job_id.clone(),
            schema_version: 1,
            available_at: now,
            published_at: None,
            dispatch_attempts: 0,
            revision: 1,
        };
        let job_proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: job_id.clone(),
            integration_account_id: conn.id.clone(),
            operation: "selective_import".to_string(),
            state: "queued".to_string(),
            revision: 1,
        };
        let resp = ServiceResponse {
            status: 202,
            etag: None,
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: JobAcceptedResponse {
                job_id: job_id.clone(),
                state: JobState::Queued,
                revision: 1,
            },
        };
        let idem_rec = self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(job, WriteCondition::MustNotExist),
                PersistenceWrite::PutOutbox(outbox, WriteCondition::MustNotExist),
                PersistenceWrite::PutJobProjection(job_proj, WriteCondition::MustNotExist),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;

        let _ = self
            .telemetry
            .notify_queue_wakeup(&ctx.scope, &job_id, 1)
            .await;
        Ok(resp)
    }

    // ========================================================================
    // Previews, Approvals & Operations
    // ========================================================================

    pub async fn create_preview(
        &self,
        ctx: &ActorContext,
        idempotency_key: &str,
        req: TaggedOperationRequest,
    ) -> ServiceResult<PreviewDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let route_key = "POST:/previews";
        let digest = Self::request_digest("POST", route_key, ctx, &req, &ctx.request_id)?;
        if let Some(cached) = self
            .check_idempotency::<PreviewDetail>(ctx, req.provider(), route_key, idem_key, &digest)
            .await?
        {
            return Ok(cached);
        }

        let (preview, detail) = self.build_preview_record(ctx, None, &req).await?;
        let resp = ServiceResponse {
            status: 201,
            etag: Some(Self::format_etag(preview.revision)),
            location: Some(format!(
                "/v1/creators/{}/integrations/previews/{}",
                ctx.creator_id.as_str(),
                preview.id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: detail,
        };
        let idem_rec = self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutIntentAndApproval(
                    IntentAndApproval::Preview(preview),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    async fn build_preview_record(
        &self,
        ctx: &ActorContext,
        existing: Option<&PreviewRecord>,
        req: &TaggedOperationRequest,
    ) -> Result<(PreviewRecord, PreviewDetail), IntegrationError> {
        let provider = req.provider();
        let conn = self
            .persistence
            .get_connection(&ctx.scope, req.connection_id())
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;
        if conn.provider != provider {
            return Err(IntegrationError::unprocessable_entity(
                "PROVIDER_MISMATCH",
                "Connection provider does not match operation provider",
                ctx.request_id.clone(),
            ));
        }

        let auth = self.authority.check_actor_authority(ctx, provider).await?;
        if !auth.creator_active || !auth.actor_allowed_manage || !auth.active_holds.is_empty() {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks management authority",
                ctx.request_id.clone(),
            ));
        }
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Provider capability summary unavailable",
                ctx.request_id.clone(),
            )
        })?;
        if ctx.scope.product_code == ProductCode::Nf
            && (cap.feature_gates.discovery || cap.feature_gates.challenges)
        {
            return Err(IntegrationError::forbidden(
                "FEATURE_DISABLED",
                "Discovery and challenges are disabled",
                ctx.request_id.clone(),
            ));
        }

        let op_name = req.operation_name().as_str();
        let mut missing_permissions = Vec::new();
        let mut warnings = Vec::new();
        if let Some(desc) = self.registry.get(provider).map(|p| p.descriptor())
            && let Some(req_scopes) = desc.scope_requirements.get(op_name)
        {
            for s in req_scopes {
                if !conn.granted_scopes.iter().any(|g| g == s) {
                    missing_permissions.push(s.clone());
                }
            }
        }

        let mut requires_approval = cap.feature_gates.organization_approval_gate_default;
        if let Some((work_id, work_rev)) = req.work_ref() {
            let w = self
                .authority
                .check_work_authority(&ctx.scope, &ctx.creator_id, work_id, work_rev, req.assets())
                .await?;
            if ctx.scope.product_code == ProductCode::Nf {
                let vis = req
                    .explicit_visibility()
                    .unwrap_or(VisibilityLevel::Private);
                evaluate_nf_adult_assurance_policy(&w, cap, vis, &ctx.request_id)?;
            }
            if ctx.scope.product_code == ProductCode::Bp
                && (w.is_organization_publication == Some(true)
                    || w.organization_approval_required == Some(true)
                    || cap.feature_gates.organization_approval_gate_default)
            {
                requires_approval = true;
            }
        }

        let audience = req
            .explicit_visibility()
            .unwrap_or(VisibilityLevel::Private);
        if !cap.audiences.is_empty() && !cap.audiences.contains(&audience) {
            return Err(IntegrationError::unprocessable_entity(
                "UNSUPPORTED_AUDIENCE",
                format!("Audience {:?} is not supported for {provider}", audience),
                ctx.request_id.clone(),
            ));
        }
        if !req.explicit_confirmation_ok() {
            warnings.push("explicit_confirmation_required".to_string());
        }

        let op_val = serde_json::to_value(req).expect("op json");
        let canonical_digest = format!(
            "sha256:{}",
            canonical_json_sha256(&json!({
                "scope": ctx.scope,
                "creatorId": ctx.creator_id,
                "applicationId": conn.application_id,
                "applicationVersion": conn.application_version,
                "transformVersion": "1",
                "operation": op_val,
            }))
            .map_err(|e| IntegrationError::bad_request(
                e.code,
                e.message,
                ctx.request_id.clone()
            ))?
        );
        let source_versions_digest = format!(
            "sha256:{}",
            canonical_json_sha256(&serde_json::to_value(req.assets()).expect("assets")).map_err(
                |e| IntegrationError::bad_request(e.code, e.message, ctx.request_id.clone())
            )?
        );

        let now = self.clock.now_iso();
        let expires_at = add_seconds_to_iso(now.as_str(), 3600);
        let preview_id = existing.map(|p| p.id.clone()).unwrap_or_else(|| {
            PreviewId::try_new(format!("prv_{}", self.clock.new_uuid_v4())).expect("prv")
        });
        let next_rev = existing.map(|p| p.revision + 1).unwrap_or(1);

        let record = PreviewRecord {
            scope: ctx.scope.clone(),
            id: preview_id.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            provider,
            operation: req.clone(),
            canonical_digest: canonical_digest.clone(),
            source_versions_digest,
            transform_version: "1".to_string(),
            application_id: conn.application_id,
            application_version: conn.application_version,
            audience,
            limits: cap.limits.clone(),
            warnings: warnings.clone(),
            missing_permissions: missing_permissions.clone(),
            requires_approval,
            approval_id: None,
            expires_at: expires_at.clone(),
            revision: next_rev,
            created_at: existing.map(|p| p.created_at.clone()).unwrap_or(now),
        };
        let detail = PreviewDetail {
            id: preview_id,
            provider,
            operation: op_name.to_string(),
            digest: canonical_digest,
            audience,
            limits: cap.limits.clone(),
            expires_at,
            warnings,
            missing_permissions,
            requires_approval,
            approval_id: None,
            revision: next_rev,
        };
        Ok((record, detail))
    }

    pub async fn get_preview(
        &self,
        ctx: &ActorContext,
        preview_id: &PreviewId,
    ) -> ServiceResult<PreviewDetail> {
        let p = self
            .persistence
            .get_preview(&ctx.scope, preview_id)
            .await?
            .filter(|x| x.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Preview not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, p.provider).await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(p.revision)),
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: PreviewDetail {
                id: p.id,
                provider: p.provider,
                operation: p.operation.operation_name().as_str().to_string(),
                digest: p.canonical_digest,
                audience: p.audience,
                limits: p.limits,
                expires_at: p.expires_at,
                warnings: p.warnings,
                missing_permissions: p.missing_permissions,
                requires_approval: p.requires_approval,
                approval_id: p.approval_id,
                revision: p.revision,
            },
        })
    }

    pub async fn update_preview(
        &self,
        ctx: &ActorContext,
        preview_id: &PreviewId,
        idempotency_key: &str,
        if_match: &str,
        req: TaggedOperationRequest,
    ) -> ServiceResult<PreviewDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("PATCH:/previews/{}", preview_id.as_str());
        let digest = Self::request_digest("PATCH", &route_key, ctx, &req, &ctx.request_id)?;

        let existing = self
            .persistence
            .get_preview(&ctx.scope, preview_id)
            .await?
            .filter(|x| x.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Preview not found",
                    ctx.request_id.clone(),
                )
            })?;
        if let Some(cached) = self
            .check_idempotency::<PreviewDetail>(
                ctx,
                existing.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }
        if existing.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let (updated, detail) = self
            .build_preview_record(ctx, Some(&existing), &req)
            .await?;
        let resp = ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(updated.revision)),
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: detail,
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        let mut writes = vec![
            PersistenceWrite::PutIntentAndApproval(
                IntentAndApproval::Preview(updated),
                WriteCondition::ExactRevision(expected_rev),
            ),
            PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
        ];
        if let Some(old_apr_id) = &existing.approval_id
            && let Some(mut old_apr) = self
                .persistence
                .get_approval(&ctx.scope, old_apr_id)
                .await?
            && old_apr.invalidated_at.is_none()
        {
            let prev_apr_rev = old_apr.revision;
            old_apr.invalidated_at = Some(self.clock.now_iso());
            old_apr.revision += 1;
            writes.push(PersistenceWrite::PutIntentAndApproval(
                IntentAndApproval::Approval(old_apr),
                WriteCondition::ExactRevision(prev_apr_rev),
            ));
        }
        self.persistence.commit(writes).await?;
        Ok(resp)
    }

    pub async fn approve_preview(
        &self,
        ctx: &ActorContext,
        preview_id: &PreviewId,
        idempotency_key: &str,
        if_match: &str,
        req: ApprovePreviewRequest,
    ) -> ServiceResult<ApprovalRecord> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/previews/{}/approvals", preview_id.as_str());
        let digest = Self::request_digest("POST", &route_key, ctx, &req, &ctx.request_id)?;

        let mut preview = self
            .persistence
            .get_preview(&ctx.scope, preview_id)
            .await?
            .filter(|x| x.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Preview not found",
                    ctx.request_id.clone(),
                )
            })?;
        if let Some(cached) = self
            .check_idempotency::<ApprovalRecord>(
                ctx,
                preview.provider,
                &route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }
        self.require_manage_authority(ctx, preview.provider).await?;
        if preview.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }
        let now = self.clock.now_iso();
        if iso_le_expiry(preview.expires_at.as_str(), now.as_str()) {
            return Err(IntegrationError::conflict(
                "PREVIEW_EXPIRED",
                "Preview has expired; create a new preview before approving",
                ctx.request_id.clone(),
                Some("create_preview".to_string()),
            ));
        }
        if preview.canonical_digest != req.digest.as_str() {
            return Err(IntegrationError::conflict(
                "DIGEST_MISMATCH",
                "Approval digest does not match preview digest",
                ctx.request_id.clone(),
                None,
            ));
        }

        let (work_id, preview_work_rev) = preview.operation.work_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "APPROVAL_WORK_REQUIRED",
                "Preview does not target a Work",
                ctx.request_id.clone(),
            )
        })?;
        if preview_work_rev != req.work_revision.as_str()
            || preview.application_id != req.application_id
            || preview.audience != req.audience
            || preview.operation.destination_id() != &req.destination_id
        {
            return Err(IntegrationError::conflict(
                "APPROVAL_BINDING_MISMATCH",
                "Approval fields do not match reviewed preview bindings",
                ctx.request_id.clone(),
                None,
            ));
        }

        let work = self
            .authority
            .check_work_authority(
                &ctx.scope,
                &ctx.creator_id,
                work_id,
                req.work_revision.as_str(),
                preview.operation.assets(),
            )
            .await?;
        if work.organization_id != req.organization_id {
            return Err(IntegrationError::conflict(
                "ORGANIZATION_MISMATCH",
                "Approval organizationId does not match Work organizationId",
                ctx.request_id.clone(),
                None,
            ));
        }

        let apr_id = ApprovalId::try_new(format!("apr_{}", self.clock.new_uuid_v4())).expect("apr");
        let bound = BoundApprovalRecord {
            scope: ctx.scope.clone(),
            id: apr_id.clone(),
            preview_id: preview.id.clone(),
            digest: preview.canonical_digest.clone(),
            organization_id: req.organization_id.clone(),
            work_id: work_id.clone(),
            work_revision: req.work_revision.clone(),
            application_id: req.application_id.clone(),
            destination_id: req.destination_id.clone(),
            audience: req.audience,
            approved_by: ctx.actor_id.clone(),
            approved_at: now.clone(),
            invalidated_at: None,
            revision: 1,
        };
        let wire = ApprovalRecord {
            id: apr_id.clone(),
            preview_id: preview.id.clone(),
            digest: preview.canonical_digest.clone(),
            organization_id: req.organization_id,
            work_id: work_id.clone(),
            work_revision: req.work_revision.as_str().to_string(),
            application_id: req.application_id,
            destination_id: req.destination_id,
            audience: req.audience,
            approved_by: ctx.actor_id.clone(),
            approved_at: now,
        };
        preview.approval_id = Some(apr_id.clone());
        preview.revision += 1;

        let resp = ServiceResponse {
            status: 201,
            etag: Some(Self::format_etag(1)),
            location: Some(format!(
                "/v1/creators/{}/integrations/previews/{}",
                ctx.creator_id.as_str(),
                preview.id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: wire,
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutIntentAndApproval(
                    IntentAndApproval::Approval(bound),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutIntentAndApproval(
                    IntentAndApproval::Preview(preview),
                    WriteCondition::ExactRevision(expected_rev),
                ),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    pub async fn list_operations(
        &self,
        ctx: &ActorContext,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<OperationListResponse> {
        let page = self
            .persistence
            .list_operation_intents(
                &ctx.scope,
                &ctx.creator_id,
                provider,
                cursor,
                limit.unwrap_or(50),
            )
            .await?;
        let providers: Vec<TargetProviderSlug> = page.items.iter().map(|o| o.provider).collect();
        self.require_list_view_authority(ctx, provider, &providers)
            .await?;
        let mut items = Vec::with_capacity(page.items.len());
        for intent in page.items {
            if let Some(job) = self.persistence.get_job(&ctx.scope, &intent.job_id).await? {
                items.push(OperationSubmissionResponse {
                    job_id: job.job_id,
                    state: job.state,
                    operation_id: intent.id,
                    revision: job.revision,
                });
            }
        }
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: OperationListResponse {
                items,
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn submit_operation(
        &self,
        ctx: &ActorContext,
        idempotency_key: &str,
        if_match: Option<&str>,
        req: SubmitOperationRequest,
    ) -> ServiceResult<OperationSubmissionResponse> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = match if_match {
            Some(im) => Some(Self::parse_if_match(im, &ctx.request_id)?),
            None => None,
        };
        let route_key = "POST:/operations";
        let digest = Self::request_digest("POST", route_key, ctx, &req, &ctx.request_id)?;

        let preview = self
            .persistence
            .get_preview(&ctx.scope, &req.preview_id)
            .await?
            .filter(|p| p.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Preview not found",
                    ctx.request_id.clone(),
                )
            })?;

        if let Some(cached) = self
            .check_idempotency::<OperationSubmissionResponse>(
                ctx,
                preview.provider,
                route_key,
                idem_key,
                &digest,
            )
            .await?
        {
            return Ok(cached);
        }

        if let Some(exp) = expected_rev
            && preview.revision != exp
        {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match preview revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let now = self.clock.now_iso();
        if iso_le_expiry(preview.expires_at.as_str(), now.as_str()) {
            return Err(IntegrationError::conflict(
                "PREVIEW_EXPIRED",
                "Preview has expired; create a new preview before executing",
                ctx.request_id.clone(),
                Some("create_preview".to_string()),
            ));
        }
        if preview.canonical_digest != req.digest.as_str() {
            return Err(IntegrationError::conflict(
                "DIGEST_MISMATCH",
                "Submitted digest does not match immutable preview digest",
                ctx.request_id.clone(),
                Some("create_preview".to_string()),
            ));
        }

        let conn = self
            .persistence
            .get_connection(&ctx.scope, preview.operation.connection_id())
            .await?
            .filter(|c| c.has_active_creator(&ctx.creator_id))
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Connection not found",
                    ctx.request_id.clone(),
                )
            })?;

        let auth = self
            .authority
            .check_actor_authority(ctx, preview.provider)
            .await?;
        let cap = auth.capability_summary.as_ref().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "CAPABILITY_UNAVAILABLE",
                "Provider capability unavailable",
                ctx.request_id.clone(),
            )
        })?;
        evaluate_registration_policy(
            &ctx.scope,
            &auth,
            cap,
            conn.registration_mode,
            &ctx.request_id,
        )?;

        let work = if let Some((work_id, work_rev)) = preview.operation.work_ref() {
            Some(
                self.authority
                    .check_work_authority(
                        &ctx.scope,
                        &ctx.creator_id,
                        work_id,
                        work_rev,
                        preview.operation.assets(),
                    )
                    .await?,
            )
        } else {
            None
        };

        let effective_approval_id = req.approval_id.clone().or(preview.approval_id.clone());
        let approval = if let Some(aid) = &effective_approval_id {
            Some(
                self.persistence
                    .get_approval(&ctx.scope, aid)
                    .await?
                    .ok_or_else(|| {
                        IntegrationError::not_found(
                            "NOT_FOUND",
                            "Approval record not found",
                            ctx.request_id.clone(),
                        )
                    })?,
            )
        } else {
            None
        };

        let required_scopes = self
            .registry
            .get(preview.provider)
            .and_then(|p| {
                p.descriptor()
                    .scope_requirements
                    .get(preview.operation.operation_name().as_str())
                    .cloned()
            })
            .unwrap_or_default();

        evaluate_execution_authority(
            &ctx.scope,
            &auth,
            cap,
            &conn,
            None,
            &preview.operation,
            &required_scopes,
            work.as_ref(),
            approval.as_ref(),
            Some(preview.canonical_digest.as_str()),
            ctx.is_operator,
            &ctx.request_id,
        )?;

        if ctx.scope.product_code == ProductCode::Bp
            && let Some(w) = &work
        {
            evaluate_bp_brand_safety_policy(
                w,
                approval.as_ref(),
                preview.canonical_digest.as_str(),
                conn.application_id.as_ref(),
                preview.operation.destination_id(),
                preview.audience,
                &ctx.request_id,
            )?;
        }

        let scheduled_at = req
            .scheduled_at
            .clone()
            .or_else(|| preview.operation.scheduled_at().cloned());
        let initial_state = match &scheduled_at {
            Some(s) if iso_gt(s.as_str(), now.as_str()) => JobState::Scheduled,
            _ => JobState::Queued,
        };
        let next_due_at = scheduled_at
            .as_ref()
            .map(|s| add_seconds_to_iso(s.as_str(), 0))
            .unwrap_or_else(|| now.clone());

        let op_id = OperationId::try_new(format!("op_{}", self.clock.new_uuid_v4())).expect("op");
        let job_id = JobId::try_new(format!("job_{}", self.clock.new_uuid_v4())).expect("job");
        let intent = OperationIntentRecord {
            scope: ctx.scope.clone(),
            id: op_id.clone(),
            creator_id: ctx.creator_id.clone(),
            preview_id: preview.id.clone(),
            approval_id: effective_approval_id.clone(),
            job_id: job_id.clone(),
            provider: preview.provider,
            digest: preview.canonical_digest.clone(),
            scheduled_at,
            submitted_by: ctx.actor_id.clone(),
            submitted_at: now.clone(),
            revision: 1,
        };

        let max_attempts = self
            .registry
            .get(preview.provider)
            .map(|p| p.descriptor().retry_guarantees.max_safe_attempts)
            .unwrap_or(3);

        let job = AttemptOutboxLease {
            scope: ctx.scope.clone(),
            job_id: job_id.clone(),
            creator_id: ctx.creator_id.clone(),
            actor_id: ctx.actor_id.clone(),
            connection_id: conn.id.clone(),
            provider: preview.provider,
            operation: preview.operation.operation_name().as_str().to_string(),
            operation_id: Some(op_id.clone()),
            work_id: preview.operation.work_ref().map(|(w, _)| w.clone()),
            payload_kind: JobPayloadKind::Operation {
                operation_id: op_id.clone(),
                operation: Box::new(preview.operation),
                approval_id: effective_approval_id,
                preview_digest: preview.canonical_digest,
            },
            state: initial_state,
            remote_state: RemoteState::Unknown,
            last_outcome: None,
            attempt: 0,
            max_attempts,
            fence_token: 0,
            lease_owner: None,
            lease_expires_at: None,
            next_due_at: next_due_at.clone(),
            cancellation_generation: 0,
            cancel_requested: false,
            checkpoint: None,
            encrypted_ticket_ref: None,
            last_confirmed_offset: None,
            provider_idempotency_key: None,
            has_unreconciled_submission_attempt: false,
            reconciliation_hint: None,
            receipt_id: None,
            safe_error: None,
            next_action: None,
            connection_revocation_generation: conn.revocation_generation,
            revision: 1,
            created_at: now.clone(),
            updated_at: now,
        };
        let outbox = OutboxEntry {
            scope: ctx.scope.clone(),
            outbox_id: format!("obx_{}", self.clock.new_uuid_v4()),
            job_id: job_id.clone(),
            schema_version: 1,
            available_at: next_due_at,
            published_at: None,
            dispatch_attempts: 0,
            revision: 1,
        };
        let job_proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: job_id.clone(),
            integration_account_id: conn.id,
            operation: job.operation.clone(),
            state: IntegrationJobSummary::projected_state(initial_state).to_string(),
            revision: 1,
        };

        let body = OperationSubmissionResponse {
            job_id: job_id.clone(),
            state: initial_state,
            operation_id: op_id,
            revision: 1,
        };
        let resp = ServiceResponse {
            status: 202,
            etag: Some(Self::format_etag(1)),
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body,
        };
        let idem_rec = self.build_idempotency_record(ctx, route_key, idem_key, digest, &resp)?;

        // Transactional durable commit of intent + job + outbox + projection + idempotency BEFORE 202
        self.persistence
            .commit(vec![
                PersistenceWrite::PutIntentAndApproval(
                    IntentAndApproval::OperationIntent(intent),
                    WriteCondition::MustNotExist,
                ),
                PersistenceWrite::PutJobAndLease(job, WriteCondition::MustNotExist),
                PersistenceWrite::PutOutbox(outbox, WriteCondition::MustNotExist),
                PersistenceWrite::PutJobProjection(job_proj, WriteCondition::MustNotExist),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;

        let _ = self
            .telemetry
            .notify_queue_wakeup(&ctx.scope, &job_id, 1)
            .await;
        Ok(resp)
    }

    // ========================================================================
    // Jobs & Receipts
    // ========================================================================

    pub async fn list_jobs(
        &self,
        ctx: &ActorContext,
        provider: Option<TargetProviderSlug>,
        state: Option<JobState>,
        work_id: Option<&WorkId>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ServiceResult<JobListResponse> {
        let page = self
            .persistence
            .list_jobs(
                &ctx.scope,
                &ctx.creator_id,
                JobFilter {
                    provider,
                    state,
                    work_id: work_id.cloned(),
                },
                cursor,
                limit.unwrap_or(50),
            )
            .await?;
        let providers: Vec<TargetProviderSlug> = page.items.iter().map(|j| j.provider).collect();
        self.require_list_view_authority(ctx, provider, &providers)
            .await?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: JobListResponse {
                items: page.items.iter().map(job_detail_from_record).collect(),
                next_cursor: page.next_cursor,
            },
        })
    }

    pub async fn get_job(&self, ctx: &ActorContext, job_id: &JobId) -> ServiceResult<JobDetail> {
        let job = self
            .persistence
            .get_job(&ctx.scope, job_id)
            .await?
            .filter(|j| j.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found("NOT_FOUND", "Job not found", ctx.request_id.clone())
            })?;
        self.require_view_authority(ctx, job.provider).await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(job.revision)),
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: job_detail_from_record(&job),
        })
    }

    pub async fn cancel_job(
        &self,
        ctx: &ActorContext,
        job_id: &JobId,
        idempotency_key: &str,
        if_match: &str,
        req: Option<JobControlRequest>,
    ) -> ServiceResult<JobDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/jobs/{}/cancel", job_id.as_str());
        let body_req = req.unwrap_or_default();
        let digest = Self::request_digest("POST", &route_key, ctx, &body_req, &ctx.request_id)?;

        let mut job = self
            .persistence
            .get_job(&ctx.scope, job_id)
            .await?
            .filter(|j| j.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found("NOT_FOUND", "Job not found", ctx.request_id.clone())
            })?;
        if let Some(cached) = self
            .check_idempotency::<JobDetail>(ctx, job.provider, &route_key, idem_key, &digest)
            .await?
        {
            return Ok(cached);
        }
        self.require_manage_authority(ctx, job.provider).await?;
        if job.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let now = self.clock.now_iso();
        let prev_rev = job.revision;
        job.cancel_requested = true;
        job.cancellation_generation += 1;

        let target_state = match job.state {
            JobState::Prepared
            | JobState::AwaitingApproval
            | JobState::Scheduled
            | JobState::Queued
            | JobState::RetryWait => JobState::Cancelled,
            JobState::RequiresAction => {
                if job.has_unreconciled_submission_attempt || job.receipt_id.is_some() {
                    return Err(IntegrationError::conflict(
                        "UNCERTAIN_REQUIRES_RECONCILE",
                        "Cannot cancel a job with an unreconciled or receipted remote write; reconcile first",
                        ctx.request_id.clone(),
                        Some("reconcile".to_string()),
                    ));
                }
                JobState::Cancelled
            }
            JobState::Running => JobState::CancelRequested,
            other => {
                return Err(IntegrationError::conflict(
                    "INVALID_STATE_TRANSITION",
                    format!("Job in state '{}' cannot be cancelled", other.as_str()),
                    ctx.request_id.clone(),
                    None,
                ));
            }
        };
        transition_job_state(&mut job, target_state, now.clone(), &ctx.request_id)?;
        job.revision += 1;

        let proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: job.job_id.clone(),
            integration_account_id: job.connection_id.clone(),
            operation: job.operation.clone(),
            state: IntegrationJobSummary::projected_state(job.state).to_string(),
            revision: job.revision,
        };
        let detail = job_detail_from_record(&job);
        let resp = ServiceResponse {
            status: 202,
            etag: Some(Self::format_etag(job.revision)),
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: detail,
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(job, WriteCondition::ExactRevision(prev_rev)),
                PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        Ok(resp)
    }

    pub async fn reconcile_job(
        &self,
        ctx: &ActorContext,
        job_id: &JobId,
        idempotency_key: &str,
        if_match: &str,
        req: Option<JobControlRequest>,
    ) -> ServiceResult<JobDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/jobs/{}/reconcile", job_id.as_str());
        let body_req = req.unwrap_or_default();
        let digest = Self::request_digest("POST", &route_key, ctx, &body_req, &ctx.request_id)?;

        let job = self
            .persistence
            .get_job(&ctx.scope, job_id)
            .await?
            .filter(|j| j.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found("NOT_FOUND", "Job not found", ctx.request_id.clone())
            })?;
        if let Some(cached) = self
            .check_idempotency::<JobDetail>(ctx, job.provider, &route_key, idem_key, &digest)
            .await?
        {
            return Ok(cached);
        }
        self.require_manage_authority(ctx, job.provider).await?;
        if job.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }

        let wctx = self.worker_ctx();
        let detail = reconcile_uncertain_job_with_idempotency(
            &wctx,
            &ctx.scope,
            job_id,
            "api-reconcile",
            Some((ctx, &route_key, idem_key, digest)),
        )
        .await?;
        Ok(ServiceResponse {
            status: 202,
            etag: Some(Self::format_etag(detail.revision)),
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: detail,
        })
    }

    pub async fn retry_job(
        &self,
        ctx: &ActorContext,
        job_id: &JobId,
        idempotency_key: &str,
        if_match: &str,
        req: Option<JobControlRequest>,
    ) -> ServiceResult<JobDetail> {
        let idem_key = Self::validate_idempotency_key(idempotency_key, &ctx.request_id)?;
        let expected_rev = Self::parse_if_match(if_match, &ctx.request_id)?;
        let route_key = format!("POST:/jobs/{}/retry", job_id.as_str());
        let body_req = req.unwrap_or_default();
        let digest = Self::request_digest("POST", &route_key, ctx, &body_req, &ctx.request_id)?;

        let mut job = self
            .persistence
            .get_job(&ctx.scope, job_id)
            .await?
            .filter(|j| j.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found("NOT_FOUND", "Job not found", ctx.request_id.clone())
            })?;
        if let Some(cached) = self
            .check_idempotency::<JobDetail>(ctx, job.provider, &route_key, idem_key, &digest)
            .await?
        {
            return Ok(cached);
        }
        if job.revision != expected_rev {
            return Err(IntegrationError::conflict(
                "STALE_REVISION",
                "If-Match revision mismatch",
                ctx.request_id.clone(),
                None,
            ));
        }
        if job.state.is_terminal() || job.state == JobState::Failed {
            return Err(IntegrationError::conflict(
                "INVALID_STATE_TRANSITION",
                format!(
                    "Illegal job transition from '{}' to 'queued'",
                    job.state.as_str()
                ),
                ctx.request_id.clone(),
                None,
            ));
        }
        if job.state == JobState::Uncertain
            || job.state == JobState::Verifying
            || job.has_unreconciled_submission_attempt
            || job.receipt_id.is_some()
        {
            return Err(IntegrationError::conflict(
                "UNCERTAIN_REQUIRES_RECONCILE",
                "Cannot retry a job with an uncertain, verifying, unreconciled, or already-submitted remote write; call reconcile first",
                ctx.request_id.clone(),
                Some("reconcile".to_string()),
            ));
        }
        if job.state == JobState::Running {
            return Err(IntegrationError::conflict(
                "LEASE_HELD",
                "Cannot retry an active running job",
                ctx.request_id.clone(),
                None,
            ));
        }

        let auth = self
            .authority
            .check_actor_authority(ctx, job.provider)
            .await?;
        if !auth.creator_active || !auth.actor_allowed_manage || !auth.active_holds.is_empty() {
            return Err(IntegrationError::forbidden(
                "AUTHORITY_REVOKED",
                "Actor lacks authority to retry job",
                ctx.request_id.clone(),
            ));
        }

        let prev_rev = job.revision;
        let now = self.clock.now_iso();
        transition_job_state(&mut job, JobState::Queued, now.clone(), &ctx.request_id)?;
        job.next_due_at = now.clone();
        job.safe_error = None;
        job.next_action = None;
        job.revision += 1;

        let outbox = OutboxEntry {
            scope: ctx.scope.clone(),
            outbox_id: format!("obx_{}", self.clock.new_uuid_v4()),
            job_id: job.job_id.clone(),
            schema_version: 1,
            available_at: now,
            published_at: None,
            dispatch_attempts: 0,
            revision: 1,
        };
        let proj = IntegrationJobSummary {
            scope: ctx.scope.clone(),
            id: job.job_id.clone(),
            integration_account_id: job.connection_id.clone(),
            operation: job.operation.clone(),
            state: "queued".to_string(),
            revision: job.revision,
        };
        let detail = job_detail_from_record(&job);
        let resp = ServiceResponse {
            status: 202,
            etag: Some(Self::format_etag(job.revision)),
            location: Some(format!(
                "/v1/creators/{}/integrations/jobs/{}",
                ctx.creator_id.as_str(),
                job.job_id.as_str()
            )),
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: detail,
        };
        let idem_rec = self.build_idempotency_record(ctx, &route_key, idem_key, digest, &resp)?;
        self.persistence
            .commit(vec![
                PersistenceWrite::PutJobAndLease(job, WriteCondition::ExactRevision(prev_rev)),
                PersistenceWrite::PutOutbox(outbox, WriteCondition::MustNotExist),
                PersistenceWrite::PutJobProjection(proj, WriteCondition::Unconditional),
                PersistenceWrite::PutIdempotency(idem_rec, WriteCondition::MustNotExist),
            ])
            .await?;
        let _ = self
            .telemetry
            .notify_queue_wakeup(&ctx.scope, job_id, 1)
            .await;
        Ok(resp)
    }

    pub async fn get_receipt(
        &self,
        ctx: &ActorContext,
        receipt_id: &ReceiptId,
    ) -> ServiceResult<ReceiptDetail> {
        let rcp = self
            .persistence
            .get_receipt(&ctx.scope, receipt_id)
            .await?
            .filter(|r| r.creator_id == ctx.creator_id)
            .ok_or_else(|| {
                IntegrationError::not_found(
                    "NOT_FOUND",
                    "Receipt not found",
                    ctx.request_id.clone(),
                )
            })?;
        self.require_view_authority(ctx, rcp.provider).await?;
        Ok(ServiceResponse {
            status: 200,
            etag: Some(Self::format_etag(rcp.revision)),
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: ReceiptDetail {
                id: rcp.id,
                provider: rcp.provider,
                operation: rcp.operation,
                remote_id: rcp.remote_id,
                remote_version: rcp.remote_version,
                observed_remote_state: rcp.observed_remote_state,
                observed_visibility: rcp.observed_visibility,
                verified_at: rcp.verified_at,
            },
        })
    }

    // ========================================================================
    // Webhooks & Worker Ticks
    // ========================================================================

    pub async fn verify_webhook_challenge(
        &self,
        provider: TargetProviderSlug,
        query: WebhookChallengeQuery,
    ) -> ServiceResult<String> {
        let adapter = self.registry.get(provider).ok_or_else(|| {
            IntegrationError::not_found(
                "NOT_FOUND",
                "Provider not registered",
                RequestId::try_new("req_wh_chal").expect("literal"),
            )
        })?;
        let ev_adapter = adapter.events().ok_or_else(|| {
            IntegrationError::unprocessable_entity(
                "UNSUPPORTED_OPERATION",
                "Provider does not support webhook challenges",
                RequestId::try_new("req_wh_chal").expect("literal"),
            )
        })?;
        let challenge = ev_adapter.verify_challenge(&query)?;
        Ok(ServiceResponse {
            status: 200,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: challenge,
        })
    }

    pub async fn ingest_webhook(
        &self,
        provider: TargetProviderSlug,
        raw_bytes: &[u8],
        headers: &BTreeMap<String, String>,
        installation_hint: Option<&str>,
        test_mode: bool,
    ) -> ServiceResult<WebhookIngressAck> {
        let wctx = self.worker_ctx();
        let res: WebhookIngestResult = ingest_webhook(
            &wctx,
            provider,
            raw_bytes,
            headers,
            installation_hint,
            test_mode,
        )
        .await?;
        Ok(ServiceResponse {
            status: 202,
            etag: None,
            location: None,
            cache_control_no_store: false,
            retry_after_seconds: None,
            body: WebhookIngressAck {
                accepted: true,
                deduplicated: res.deduplicated,
                delivery_id: res.delivery_id,
                received_at: res.received_at,
            },
        })
    }

    pub async fn dispatch_outbox_tick(
        &self,
        scope: &ScopeKey,
        grace_seconds: u64,
        limit: u32,
    ) -> Result<usize, IntegrationError> {
        let wctx = self.worker_ctx();
        dispatch_outbox_tick(&wctx, scope, grace_seconds, limit).await
    }

    pub async fn process_job_tick(
        &self,
        scope: &ScopeKey,
        job_id: &JobId,
        worker_id: &str,
        lease_duration_seconds: u64,
    ) -> Result<JobDetail, IntegrationError> {
        let wctx = self.worker_ctx();
        crate::worker::claim_and_execute_job(
            &wctx,
            scope,
            job_id,
            worker_id,
            lease_duration_seconds,
        )
        .await
    }

    pub async fn scan_and_run_due_jobs(
        &self,
        scope: &ScopeKey,
        worker_id: &str,
        lease_duration_seconds: u64,
        limit: u32,
    ) -> Result<Vec<JobDetail>, IntegrationError> {
        let wctx = self.worker_ctx();
        scan_and_run_due_jobs(&wctx, scope, worker_id, lease_duration_seconds, limit).await
    }

    pub async fn reconcile_uncertain_job(
        &self,
        scope: &ScopeKey,
        job_id: &JobId,
        worker_id: &str,
    ) -> Result<JobDetail, IntegrationError> {
        let wctx = self.worker_ctx();
        reconcile_uncertain_job(&wctx, scope, job_id, worker_id).await
    }
}

#[allow(dead_code)]
fn _unused_alert(_a: SecurityAlertKind, _l: LabelString, _ns: NonEmptyString, _p: ProviderLimits) {}
