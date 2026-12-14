use crate::ports::SecretReference;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use ubeeq_integration_contracts::{
    ActorId, ApplicationId, ApprovalId, AssetId, AttemptId, CellId, ConnectionHealth, ConnectionId,
    CreatorId, DeliveryId, DestinationId, EventId, ImportItemSelection, ImportMode,
    IntegrationError, InventoryId, InventoryItemId, IsoTimestamp, JobId, JobState, LocalReturnPath,
    NonEmptyString, OperationId, OrganizationId, PreviewId, ProductCode, ReceiptId,
    ReconciliationHint, RegistrationMode, RemoteState, StepCheckpoint, StepOutcomeKind,
    TaggedOperationRequest, TargetProviderSlug, TenantId, VisibilityLevel, WorkId,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeKey {
    pub product_code: ProductCode,
    pub tenant_id: TenantId,
    pub cell_id: CellId,
}

impl ScopeKey {
    pub fn new(product_code: ProductCode, tenant_id: TenantId, cell_id: CellId) -> Self {
        Self {
            product_code,
            tenant_id,
            cell_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paged<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobFilter {
    pub provider: Option<TargetProviderSlug>,
    pub state: Option<JobState>,
    pub work_id: Option<WorkId>,
}

// ============================================================================
// Record 1: Registration, Authorization & Binding
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationRecord {
    pub scope: ScopeKey,
    pub id: ApplicationId,
    pub creator_id: CreatorId,
    pub provider: TargetProviderSlug,
    pub label: String,
    pub registration_mode: RegistrationMode,
    pub instance_url: Option<String>,
    pub version: u64,
    pub callback_url: String,
    pub secret_ref: SecretReference,
    pub revision: u64,
    pub created_at: IsoTimestamp,
    pub updated_at: IsoTimestamp,
    pub deleted_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentAttemptRecord {
    pub scope: ScopeKey,
    pub attempt_id: AttemptId,
    pub provider: TargetProviderSlug,
    pub registration_mode: RegistrationMode,
    pub application_id: Option<ApplicationId>,
    pub application_version: Option<u64>,
    pub actor_id: ActorId,
    pub creator_id: CreatorId,
    pub issuer: String,
    #[serde(default)]
    pub instance_url: Option<String>,
    pub exact_callback_url: String,
    pub requested_scopes: Vec<String>,
    pub return_path: LocalReturnPath,
    pub state_nonce_hash: String,
    pub pkce_verifier_secret_ref: Option<SecretReference>,
    pub oauth1_token_secret_ref: Option<SecretReference>,
    pub target_connection_id: Option<ConnectionId>,
    pub min_revocation_generation: u64,
    pub expires_at: IsoTimestamp,
    #[serde(default)]
    pub claim_in_progress: bool,
    pub consumed_at: Option<IsoTimestamp>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedCreatorBinding {
    pub creator_id: CreatorId,
    pub allowed_destination_ids: Vec<DestinationId>,
    pub bound_at: IsoTimestamp,
    pub detached_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionGrantRecord {
    pub scope: ScopeKey,
    pub id: ConnectionId,
    pub owner_creator_id: CreatorId,
    pub provider: TargetProviderSlug,
    pub registration_mode: RegistrationMode,
    pub application_id: Option<ApplicationId>,
    pub application_version: Option<u64>,
    pub issuer: String,
    pub instance_url: Option<String>,
    pub installation_id: Option<String>,
    pub test_mode: bool,
    pub remote_subject_id: String,
    pub remote_handle: Option<String>,
    pub granted_scopes: Vec<String>,
    pub secret_ref: Option<SecretReference>,
    pub token_expires_at: Option<IsoTimestamp>,
    pub cooldown_until: Option<IsoTimestamp>,
    pub health: ConnectionHealth,
    pub display_label: String,
    pub revocation_generation: u64,
    pub disconnected_at: Option<IsoTimestamp>,
    pub refresh_lease_owner: Option<String>,
    pub refresh_lease_expires_at: Option<IsoTimestamp>,
    pub token_revision: u64,
    pub creator_bindings: Vec<SharedCreatorBinding>,
    pub last_verified_at: Option<IsoTimestamp>,
    pub revision: u64,
    pub created_at: IsoTimestamp,
    pub updated_at: IsoTimestamp,
}

impl ConnectionGrantRecord {
    pub fn has_active_creator(&self, creator_id: &CreatorId) -> bool {
        if self.creator_bindings.is_empty() {
            return self.owner_creator_id == *creator_id;
        }
        self.creator_bindings
            .iter()
            .any(|b| b.creator_id == *creator_id && b.detached_at.is_none())
    }

    pub fn active_creator_ids(&self) -> Vec<CreatorId> {
        let mut ids: Vec<CreatorId> = self
            .creator_bindings
            .iter()
            .filter(|b| b.detached_at.is_none())
            .map(|b| b.creator_id.clone())
            .collect();
        if ids.is_empty() && self.disconnected_at.is_none() {
            ids.push(self.owner_creator_id.clone());
        }
        ids
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "recordKind", rename_all = "snake_case")]
pub enum RegistrationAuthorizationBinding {
    Application(ApplicationRecord),
    ConsentAttempt(ConsentAttemptRecord),
    ConnectionGrant(ConnectionGrantRecord),
}

// ============================================================================
// Record 2: Inventory & Source Mapping
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventorySnapshotRecord {
    pub scope: ScopeKey,
    pub id: InventoryId,
    pub connection_id: ConnectionId,
    pub creator_id: CreatorId,
    pub destination_id: Option<DestinationId>,
    pub status: JobState,
    pub max_items: u32,
    pub committed_cursor: Option<String>,
    pub watermark_at: Option<IsoTimestamp>,
    pub item_count: u64,
    pub revision: u64,
    pub created_at: IsoTimestamp,
    pub updated_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryItemRecord {
    pub scope: ScopeKey,
    pub id: InventoryItemId,
    pub inventory_id: InventoryId,
    pub connection_id: ConnectionId,
    pub remote_id: String,
    pub remote_owner: String,
    pub object_kind: String,
    pub parent_remote_id: Option<String>,
    pub title: String,
    pub remote_revision: String,
    pub import_mode: ImportMode,
    pub tombstoned: bool,
    pub metadata: BTreeMap<String, Value>,
    pub position: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceMappingRecord {
    pub scope: ScopeKey,
    pub creator_id: CreatorId,
    pub provider: TargetProviderSlug,
    pub remote_owner: String,
    pub object_kind: String,
    pub remote_id: String,
    pub local_work_id: WorkId,
    pub last_seen_remote_revision: String,
    pub last_imported_mode: ImportMode,
    pub quarantine_asset_ids: Vec<AssetId>,
    pub tombstoned: bool,
    pub revision: u64,
    pub updated_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "recordKind", rename_all = "snake_case")]
pub enum InventorySourceMapping {
    Snapshot(InventorySnapshotRecord),
    Item(InventoryItemRecord),
    SourceMapping(SourceMappingRecord),
}

// ============================================================================
// Record 3: Intent & Approval
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRecord {
    pub scope: ScopeKey,
    pub id: PreviewId,
    pub creator_id: CreatorId,
    pub actor_id: ActorId,
    pub provider: TargetProviderSlug,
    pub operation: TaggedOperationRequest,
    pub canonical_digest: String,
    pub source_versions_digest: String,
    pub transform_version: String,
    pub application_id: Option<ApplicationId>,
    pub application_version: Option<u64>,
    pub audience: VisibilityLevel,
    pub limits: ubeeq_integration_contracts::ProviderLimits,
    pub warnings: Vec<String>,
    pub missing_permissions: Vec<String>,
    pub requires_approval: bool,
    pub approval_id: Option<ApprovalId>,
    pub expires_at: IsoTimestamp,
    pub revision: u64,
    pub created_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundApprovalRecord {
    pub scope: ScopeKey,
    pub id: ApprovalId,
    pub preview_id: PreviewId,
    pub digest: String,
    pub organization_id: Option<OrganizationId>,
    pub work_id: WorkId,
    pub work_revision: NonEmptyString,
    pub application_id: Option<ApplicationId>,
    pub destination_id: DestinationId,
    pub audience: VisibilityLevel,
    pub approved_by: ActorId,
    pub approved_at: IsoTimestamp,
    pub invalidated_at: Option<IsoTimestamp>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationIntentRecord {
    pub scope: ScopeKey,
    pub id: OperationId,
    pub creator_id: CreatorId,
    pub preview_id: PreviewId,
    pub approval_id: Option<ApprovalId>,
    pub job_id: JobId,
    pub provider: TargetProviderSlug,
    pub digest: String,
    pub scheduled_at: Option<IsoTimestamp>,
    pub submitted_by: ActorId,
    pub submitted_at: IsoTimestamp,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "recordKind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum IntentAndApproval {
    Preview(PreviewRecord),
    Approval(BoundApprovalRecord),
    OperationIntent(OperationIntentRecord),
}

// ============================================================================
// Record 4: Attempt, Outbox & Lease
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobPayloadKind {
    Operation {
        operation_id: OperationId,
        operation: Box<TaggedOperationRequest>,
        approval_id: Option<ApprovalId>,
        preview_digest: String,
    },
    InventorySnapshot {
        inventory_id: InventoryId,
        destination_id: Option<DestinationId>,
        max_items: u32,
        cursor: Option<String>,
    },
    SelectiveImport {
        inventory_id: InventoryId,
        items: Vec<ImportItemSelection>,
        import_mode: ImportMode,
    },
    RemoteRevocation {
        connection_id: ConnectionId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptOutboxLease {
    pub scope: ScopeKey,
    pub job_id: JobId,
    pub creator_id: CreatorId,
    pub actor_id: ActorId,
    pub connection_id: ConnectionId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub operation_id: Option<OperationId>,
    pub work_id: Option<WorkId>,
    pub payload_kind: JobPayloadKind,
    pub state: JobState,
    pub remote_state: RemoteState,
    pub last_outcome: Option<StepOutcomeKind>,
    pub attempt: u32,
    pub max_attempts: u32,
    pub fence_token: u64,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<IsoTimestamp>,
    pub next_due_at: IsoTimestamp,
    pub cancellation_generation: u64,
    pub cancel_requested: bool,
    pub checkpoint: Option<StepCheckpoint>,
    pub encrypted_ticket_ref: Option<SecretReference>,
    pub last_confirmed_offset: Option<u64>,
    pub provider_idempotency_key: Option<String>,
    pub has_unreconciled_submission_attempt: bool,
    pub reconciliation_hint: Option<ReconciliationHint>,
    pub receipt_id: Option<ReceiptId>,
    pub safe_error: Option<IntegrationError>,
    pub next_action: Option<String>,
    pub connection_revocation_generation: u64,
    pub revision: u64,
    pub created_at: IsoTimestamp,
    pub updated_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEntry {
    pub scope: ScopeKey,
    pub outbox_id: String,
    pub job_id: JobId,
    pub schema_version: u32,
    pub available_at: IsoTimestamp,
    pub published_at: Option<IsoTimestamp>,
    pub dispatch_attempts: u32,
    pub revision: u64,
}

// ============================================================================
// Record 5: Receipt, Event Inbox & Activity
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptRecord {
    pub scope: ScopeKey,
    pub id: ReceiptId,
    pub job_id: JobId,
    pub connection_id: ConnectionId,
    pub creator_id: CreatorId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub work_id: Option<WorkId>,
    pub remote_id: String,
    pub remote_version: Option<String>,
    pub observed_remote_state: RemoteState,
    pub observed_visibility: VisibilityLevel,
    pub verified_at: IsoTimestamp,
    pub provenance: BTreeMap<String, Value>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookInboxRecord {
    pub scope: ScopeKey,
    pub delivery_id: DeliveryId,
    pub provider: TargetProviderSlug,
    pub installation_id: String,
    pub test_mode: bool,
    pub dedup_key: String,
    pub signature_verified: bool,
    pub hint_only: bool,
    pub provider_revision: Option<u64>,
    pub echo_suppressed: bool,
    pub processed_at: Option<IsoTimestamp>,
    pub received_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEventRecord {
    pub scope: ScopeKey,
    pub id: EventId,
    pub connection_id: ConnectionId,
    pub creator_id: CreatorId,
    pub event_type: String,
    pub summary: String,
    pub occurred_at: IsoTimestamp,
    pub safe_metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "recordKind", rename_all = "snake_case")]
pub enum ReceiptAndEventInbox {
    Receipt(ReceiptRecord),
    WebhookInbox(WebhookInboxRecord),
    Activity(ActivityEventRecord),
}

// ============================================================================
// Record 6: Membership Projection
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualMembershipOverride {
    pub grant_active: bool,
    pub reason: String,
    pub set_by: ActorId,
    pub set_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentedIdentityLinkRecord {
    pub scope: ScopeKey,
    pub mapping_id: String,
    pub creator_id: CreatorId,
    pub source_provider: TargetProviderSlug,
    pub source_member_id: String,
    pub target_provider: TargetProviderSlug,
    pub target_destination_id: DestinationId,
    pub consent_recorded_at: IsoTimestamp,
    pub consent_actor_id: ActorId,
    pub predated_integration: bool,
    pub manual_override: Option<ManualMembershipOverride>,
    pub revoked_at: Option<IsoTimestamp>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MembershipStateRecord {
    pub scope: ScopeKey,
    pub campaign_id: String,
    pub member_id: String,
    pub test_mode: bool,
    pub tier_id: String,
    pub active: bool,
    pub effective_from: IsoTimestamp,
    pub effective_until: Option<IsoTimestamp>,
    pub last_provider_revision: u64,
    pub last_event_occurred_at: IsoTimestamp,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedGrantRecord {
    pub scope: ScopeKey,
    pub grant_id: String,
    pub source_campaign_id: String,
    pub source_member_id: String,
    pub mapping_id: String,
    pub test_mode: bool,
    pub target_provider: TargetProviderSlug,
    pub target_destination_id: DestinationId,
    pub remote_subscriber_id: String,
    pub active: bool,
    pub pre_existing_subscriber: bool,
    pub revoked_by_source_at: Option<IsoTimestamp>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "recordKind", rename_all = "snake_case")]
pub enum MembershipProjection {
    IdentityLink(ConsentedIdentityLinkRecord),
    MembershipState(MembershipStateRecord),
    DerivedGrant(DerivedGrantRecord),
}

// ============================================================================
// Retained Projections & HTTP Idempotency
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationAccountSummary {
    pub scope: ScopeKey,
    pub id: ConnectionId,
    pub creator_id: CreatorId,
    pub connector_id: TargetProviderSlug,
    pub credential_reference: Option<SecretReference>,
    pub health: ConnectionHealth,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationJobSummary {
    pub scope: ScopeKey,
    pub id: JobId,
    pub integration_account_id: ConnectionId,
    pub operation: String,
    pub state: String,
    pub revision: u64,
}

impl IntegrationJobSummary {
    pub fn projected_state(state: JobState) -> &'static str {
        match state {
            JobState::Prepared
            | JobState::AwaitingApproval
            | JobState::Scheduled
            | JobState::Queued => "queued",
            JobState::Running
            | JobState::Verifying
            | JobState::RetryWait
            | JobState::CancelRequested => "running",
            JobState::Succeeded | JobState::HandedOff => "completed",
            JobState::Cancelled => "cancelled",
            JobState::RequiresAction | JobState::Uncertain | JobState::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdempotencyRecord {
    pub scope: ScopeKey,
    pub creator_id: CreatorId,
    pub actor_id: ActorId,
    pub route_key: String,
    pub idempotency_key: String,
    pub request_digest: String,
    pub response_status: u16,
    pub response_headers: BTreeMap<String, String>,
    pub response_body_json: Value,
    pub created_at: IsoTimestamp,
    pub expires_at: IsoTimestamp,
}
