use crate::records::{
    ActivityEventRecord, ApplicationRecord, AttemptOutboxLease, BoundApprovalRecord,
    ConnectionGrantRecord, ConsentAttemptRecord, ConsentedIdentityLinkRecord, DerivedGrantRecord,
    IdempotencyRecord, IntegrationAccountSummary, IntegrationJobSummary, IntentAndApproval,
    InventoryItemRecord, InventorySnapshotRecord, InventorySourceMapping, JobFilter,
    MembershipProjection, MembershipStateRecord, OperationIntentRecord, OutboxEntry, Paged,
    PreviewRecord, ReceiptAndEventInbox, ReceiptRecord, RegistrationAuthorizationBinding, ScopeKey,
    SourceMappingRecord, WebhookInboxRecord,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ubeeq_integration_contracts::{
    ActorId, ApplicationId, ApprovalId, AssetId, AssetReference, AttemptId, BoxFuture, CellId,
    ConnectionId, CreatorId, DestinationId, IntegrationError, InventoryId, IsoTimestamp, JobId,
    JobState, NonEmptyString, OperationId, OrganizationId, PreviewId, ProductCode,
    ProviderCapabilitySummary, ProviderHttpRequest, ProviderHttpResponse, QuarantineMediaSink,
    QuarantineMediaSource, ReceiptId, RegistrationMode, RemoteState, RequestId, StepOutcomeKind,
    TargetProviderSlug, TransportError, VisibilityLevel, WorkId,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActorContext {
    pub scope: ScopeKey,
    pub creator_id: CreatorId,
    pub actor_id: ActorId,
    pub actor_roles: Vec<String>,
    pub organization_id: Option<OrganizationId>,
    pub is_operator: bool,
    pub request_id: RequestId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthoritySnapshot {
    pub actor_allowed_manage: bool,
    pub actor_allowed_view: bool,
    pub creator_active: bool,
    pub active_holds: Vec<String>,
    pub plan_code: Option<String>,
    pub own_app_entitled: bool,
    pub billing_independent: bool,
    pub capability_summary: Option<ProviderCapabilitySummary>,
    pub quota_remaining: Option<u64>,
    pub monthly_budget_ok: bool,
    pub regional_policy_ok: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaScanStatus {
    Pending,
    Clean,
    Infected,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedAssetMeta {
    pub asset_id: AssetId,
    pub version: NonEmptyString,
    pub sha256: Option<String>,
    pub mime_type: String,
    pub size_bytes: u64,
    pub is_private_original: bool,
    pub scan_status: MediaScanStatus,
    pub ai_generated: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAuthoritySnapshot {
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub owner_creator_id: CreatorId,
    pub organization_id: Option<OrganizationId>,
    pub assets: Vec<AuthorizedAssetMeta>,
    pub content_classification: Option<String>,
    pub ai_labels: Vec<String>,
    pub rights_attested: bool,
    pub adult_attested: bool,
    pub consent_attested: bool,
    // Product B (NF) eligibility signals
    pub violence_or_exploitation_signal: bool,
    pub nudity_signal: Option<String>,
    pub adult_subject_assurance_confirmed: Option<bool>,
    pub detected_min_age_estimate: Option<f64>,
    pub age_detection_confidence: Option<f64>,
    // Product C (BP) brand-safety & org approval context
    pub trademark_or_deceptive_claim_signal: bool,
    pub text_safety_flags: Vec<String>,
    pub is_organization_publication: Option<bool>,
    pub organization_approval_required: Option<bool>,
    pub publication_approved_by_admin: Option<bool>,
    pub approved_work_revision: Option<String>,
    pub approved_digest: Option<String>,
    pub approved_application_id: Option<ApplicationId>,
    pub approved_destination_id: Option<DestinationId>,
    pub approved_audience: Option<VisibilityLevel>,
}

pub trait HostAuthorityPort: Send + Sync {
    fn check_actor_authority<'a>(
        &'a self,
        ctx: &'a ActorContext,
        provider: TargetProviderSlug,
    ) -> BoxFuture<'a, Result<AuthoritySnapshot, IntegrationError>>;

    fn list_provider_capabilities<'a>(
        &'a self,
        ctx: &'a ActorContext,
    ) -> BoxFuture<'a, Result<Vec<ProviderCapabilitySummary>, IntegrationError>>;

    fn check_work_authority<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        work_id: &'a WorkId,
        work_revision: &'a str,
        asset_refs: &'a [AssetReference],
    ) -> BoxFuture<'a, Result<WorkAuthoritySnapshot, IntegrationError>>;

    fn check_shared_admin_authority<'a>(
        &'a self,
        scope: &'a ScopeKey,
        actor_id: &'a ActorId,
        affected_creator_ids: &'a [CreatorId],
    ) -> BoxFuture<'a, Result<bool, IntegrationError>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretReference(pub NonEmptyString);

impl SecretReference {
    pub fn try_new(value: impl Into<String>) -> Result<Self, IntegrationError> {
        let s = NonEmptyString::try_new(value).map_err(|e| {
            IntegrationError::bad_request(
                "INVALID_SECRET_REF",
                e.to_string(),
                RequestId::try_new("req_secret").expect("literal"),
            )
        })?;
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPayload {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_secret: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub api_key: Option<String>,
    pub webhook_secret: Option<String>,
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedAppCredentials {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub callback_url: String,
}

pub trait HostSecretPort: Send + Sync {
    fn put_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        owner_id: &'a str,
        purpose: &'a str,
        plaintext_json: &'a [u8],
    ) -> BoxFuture<'a, Result<SecretReference, IntegrationError>>;

    fn get_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
    ) -> BoxFuture<'a, Result<Vec<u8>, IntegrationError>>;

    fn rotate_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
        new_plaintext_json: &'a [u8],
    ) -> BoxFuture<'a, Result<SecretReference, IntegrationError>>;

    fn revoke_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
    ) -> BoxFuture<'a, Result<(), IntegrationError>>;

    fn resolve_managed_app_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
    ) -> BoxFuture<'a, Result<ManagedAppCredentials, IntegrationError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteCondition {
    MustNotExist,
    ExactRevision(u64),
    ActiveLease {
        fence_token: u64,
        lease_owner: String,
    },
    Unconditional,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum PersistenceWrite {
    PutRegistration(RegistrationAuthorizationBinding, WriteCondition),
    PutInventory(InventorySourceMapping, WriteCondition),
    PutIntentAndApproval(IntentAndApproval, WriteCondition),
    PutJobAndLease(AttemptOutboxLease, WriteCondition),
    PutOutbox(OutboxEntry, WriteCondition),
    PutReceiptAndEvent(ReceiptAndEventInbox, WriteCondition),
    PutMembership(MembershipProjection, WriteCondition),
    PutIdempotency(IdempotencyRecord, WriteCondition),
    PutAccountProjection(IntegrationAccountSummary, WriteCondition),
    PutJobProjection(IntegrationJobSummary, WriteCondition),
}

pub trait HostPersistencePort: Send + Sync {
    fn commit<'a>(
        &'a self,
        writes: Vec<PersistenceWrite>,
    ) -> BoxFuture<'a, Result<(), IntegrationError>>;

    // 1. Registration, Authorization & Binding
    fn get_application<'a>(
        &'a self,
        scope: &'a ScopeKey,
        app_id: &'a ApplicationId,
    ) -> BoxFuture<'a, Result<Option<ApplicationRecord>, IntegrationError>>;

    fn list_applications<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ApplicationRecord>, IntegrationError>>;

    fn count_bound_connections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        app_id: &'a ApplicationId,
    ) -> BoxFuture<'a, Result<u64, IntegrationError>>;

    fn get_oauth_attempt<'a>(
        &'a self,
        scope: &'a ScopeKey,
        attempt_id: &'a AttemptId,
    ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>>;

    fn get_oauth_attempt_by_state_hash<'a>(
        &'a self,
        provider: TargetProviderSlug,
        state_nonce_hash: &'a str,
    ) -> BoxFuture<'a, Result<Option<ConsentAttemptRecord>, IntegrationError>>;

    fn get_connection<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
    ) -> BoxFuture<'a, Result<Option<ConnectionGrantRecord>, IntegrationError>>;

    fn list_connections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ConnectionGrantRecord>, IntegrationError>>;

    fn list_connections_by_installation<'a>(
        &'a self,
        provider: TargetProviderSlug,
        installation_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<ConnectionGrantRecord>, IntegrationError>>;

    // 2. Inventory & Source Mapping
    fn get_inventory<'a>(
        &'a self,
        scope: &'a ScopeKey,
        inventory_id: &'a InventoryId,
    ) -> BoxFuture<'a, Result<Option<InventorySnapshotRecord>, IntegrationError>>;

    fn list_inventories<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<InventorySnapshotRecord>, IntegrationError>>;

    fn list_inventory_items<'a>(
        &'a self,
        scope: &'a ScopeKey,
        inventory_id: &'a InventoryId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<InventoryItemRecord>, IntegrationError>>;

    fn get_source_mapping_by_remote<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: TargetProviderSlug,
        remote_owner: &'a str,
        object_kind: &'a str,
        remote_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<SourceMappingRecord>, IntegrationError>>;

    // 3. Intent & Approval
    fn get_preview<'a>(
        &'a self,
        scope: &'a ScopeKey,
        preview_id: &'a PreviewId,
    ) -> BoxFuture<'a, Result<Option<PreviewRecord>, IntegrationError>>;

    fn get_approval<'a>(
        &'a self,
        scope: &'a ScopeKey,
        approval_id: &'a ApprovalId,
    ) -> BoxFuture<'a, Result<Option<BoundApprovalRecord>, IntegrationError>>;

    fn get_operation_intent<'a>(
        &'a self,
        scope: &'a ScopeKey,
        operation_id: &'a OperationId,
    ) -> BoxFuture<'a, Result<Option<OperationIntentRecord>, IntegrationError>>;

    fn list_operation_intents<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        provider: Option<TargetProviderSlug>,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<OperationIntentRecord>, IntegrationError>>;

    // 4. Attempt, Outbox & Lease
    fn get_job<'a>(
        &'a self,
        scope: &'a ScopeKey,
        job_id: &'a JobId,
    ) -> BoxFuture<'a, Result<Option<AttemptOutboxLease>, IntegrationError>>;

    fn list_jobs<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        filter: JobFilter,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<AttemptOutboxLease>, IntegrationError>>;

    fn list_due_jobs<'a>(
        &'a self,
        scope: &'a ScopeKey,
        now_iso: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<AttemptOutboxLease>, IntegrationError>>;

    fn list_unpublished_outbox<'a>(
        &'a self,
        scope: &'a ScopeKey,
        older_than_iso: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<OutboxEntry>, IntegrationError>>;

    // 5. Receipt, Event Inbox & Activity
    fn get_receipt<'a>(
        &'a self,
        scope: &'a ScopeKey,
        receipt_id: &'a ReceiptId,
    ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>>;

    fn get_receipt_by_remote<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
        remote_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ReceiptRecord>, IntegrationError>>;

    fn get_inbox_event<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
        installation_id: &'a str,
        test_mode: bool,
        delivery_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<WebhookInboxRecord>, IntegrationError>>;

    fn list_connection_activity<'a>(
        &'a self,
        scope: &'a ScopeKey,
        connection_id: &'a ConnectionId,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Paged<ActivityEventRecord>, IntegrationError>>;

    // 6. Membership Projection
    fn get_membership_link<'a>(
        &'a self,
        scope: &'a ScopeKey,
        mapping_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<ConsentedIdentityLinkRecord>, IntegrationError>>;

    fn get_membership_state<'a>(
        &'a self,
        scope: &'a ScopeKey,
        campaign_id: &'a str,
        member_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Option<MembershipStateRecord>, IntegrationError>>;

    fn list_derived_grants_for_source<'a>(
        &'a self,
        scope: &'a ScopeKey,
        source_campaign_id: &'a str,
        member_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>>;

    fn list_derived_grants_for_target<'a>(
        &'a self,
        scope: &'a ScopeKey,
        target_provider: TargetProviderSlug,
        target_destination_id: &'a DestinationId,
        remote_subscriber_id: &'a str,
        test_mode: bool,
    ) -> BoxFuture<'a, Result<Vec<DerivedGrantRecord>, IntegrationError>>;

    // Idempotency & Retained Projections
    fn get_idempotency<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        actor_id: &'a ActorId,
        route_key: &'a str,
        idempotency_key: &'a str,
    ) -> BoxFuture<'a, Result<Option<IdempotencyRecord>, IntegrationError>>;

    fn list_account_projections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
    ) -> BoxFuture<'a, Result<Vec<IntegrationAccountSummary>, IntegrationError>>;

    fn list_job_projections<'a>(
        &'a self,
        scope: &'a ScopeKey,
        integration_account_id: &'a ConnectionId,
    ) -> BoxFuture<'a, Result<Vec<IntegrationJobSummary>, IntegrationError>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedMediaReceipt {
    pub quarantine_ref: NonEmptyString,
    pub sha256: String,
    pub size_bytes: u64,
    pub mime_type: String,
    pub scan_status: MediaScanStatus,
    pub expires_at: IsoTimestamp,
}

pub trait HostMediaPort: Send + Sync {
    fn open_read_stream<'a>(
        &'a self,
        scope: &'a ScopeKey,
        asset_id: &'a AssetId,
        version: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Box<dyn QuarantineMediaSource>, IntegrationError>>;

    fn open_quarantine_sink<'a>(
        &'a self,
        scope: &'a ScopeKey,
        creator_id: &'a CreatorId,
        expected_mime: &'a str,
        max_bytes: u64,
        ttl_seconds: u64,
    ) -> BoxFuture<'a, Result<Box<dyn QuarantineMediaSink>, IntegrationError>>;

    fn mint_scoped_derivative_url<'a>(
        &'a self,
        scope: &'a ScopeKey,
        asset_id: &'a AssetId,
        version: &'a str,
        ttl_seconds: u64,
    ) -> BoxFuture<'a, Result<String, IntegrationError>>;

    fn cleanup_quarantine<'a>(
        &'a self,
        scope: &'a ScopeKey,
        quarantine_ref: &'a str,
    ) -> BoxFuture<'a, Result<(), IntegrationError>>;
}

pub trait OutboundHttpPort: Send + Sync {
    fn send<'a>(
        &'a self,
        request: ProviderHttpRequest,
    ) -> BoxFuture<'a, Result<ProviderHttpResponse, TransportError>>;
}

pub trait ClockPort: Send + Sync {
    fn now_unix_millis(&self) -> i64;
    fn now_iso(&self) -> IsoTimestamp;
    fn new_uuid_v4(&self) -> String;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionTelemetryEvent {
    pub correlation_id: RequestId,
    pub product_code: ProductCode,
    pub cell_id: CellId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub registration_mode: RegistrationMode,
    pub attempt: u32,
    pub from_state: JobState,
    pub to_state: JobState,
    pub remote_state: RemoteState,
    pub duration_ms: u64,
    pub outcome_kind: Option<StepOutcomeKind>,
    pub safe_reason_code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityAlertKind {
    UnauthorizedDisclosureBlocked,
    CrossTenantAccessAttempt,
    DuplicateEffectPrevented,
    ApprovalBypassBlocked,
    WebhookSignatureRejected,
    CredentialRedactionTriggered,
}

pub trait TelemetryPort: Send + Sync {
    fn record_transition(&self, event: TransitionTelemetryEvent);
    fn record_metric(&self, name: &'static str, value: f64, labels: &[(&'static str, &str)]);
    fn emit_security_alert(&self, kind: SecurityAlertKind, scope: &ScopeKey, detail: &str);
    fn notify_queue_wakeup<'a>(
        &'a self,
        scope: &'a ScopeKey,
        job_id: &'a JobId,
        schema_version: u32,
    ) -> BoxFuture<'a, Result<(), IntegrationError>>;
}
