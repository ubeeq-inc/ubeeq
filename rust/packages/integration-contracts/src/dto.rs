use crate::enums::{
    AssetRole, AvailabilityState, ConnectionHealth, ConnectionRemediation, FitRating, ImportMode,
    JobState, ManifestProductCode, OperationIntent, OutcomeStatus, OwnerModel, PriorityTier,
    ProviderReadiness, RegistrationMode, RemoteState, StepOutcomeKind, TargetProviderSlug,
    VisibilityLevel,
};
use crate::error::IntegrationError;
use crate::ids::{
    ActorId, ApplicationId, ApprovalId, AssetId, AttemptId, ConnectionId, CreatorId, DeliveryId,
    DestinationId, EventId, InventoryId, InventoryItemId, IsoTimestamp, JobId, LabelString,
    LocalReturnPath, NonEmptyString, NonEmptyVec, OperationId, OrganizationId, PreviewId,
    ProviderId, ReceiptId, WorkId,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssetReference {
    pub id: AssetId,
    pub version: NonEmptyString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AssetRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLimits {
    pub max_file_bytes: u64,
    pub max_items_per_batch: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_caption_chars: Option<u32>,
    pub requests_per_minute: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperatorDiagnostics {
    pub manifest_id: String,
    pub policy_id: String,
    pub exception_ids: Vec<String>,
    pub blocking_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured_redirect_uri: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderOperationCapability {
    pub operation: NonEmptyString,
    pub enabled: bool,
    pub customer_enabled: bool,
    pub operator_visible: bool,
    pub status: OutcomeStatus,
    pub policy_gates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserved_existing_behavior: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderFeatureGates {
    pub discovery: bool,
    pub challenges: bool,
    pub organizations: bool,
    pub organization_approval_gate_default: bool,
    pub linkedin_organization_publishing: bool,
    pub adult_assurance_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanEligibility {
    pub eligible: bool,
    pub requires_paid_plan_for_own_app: bool,
    pub minimum_plan_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCapabilitySummary {
    pub provider_id: ProviderId,
    pub provider: TargetProviderSlug,
    pub display_name: String,
    pub priority: PriorityTier,
    pub product_code: ManifestProductCode,
    pub fit: FitRating,
    pub availability: AvailabilityState,
    pub owner_model: OwnerModel,
    pub registration_modes: Vec<RegistrationMode>,
    pub plan_eligibility: PlanEligibility,
    pub feature_gates: ProviderFeatureGates,
    pub limits: ProviderLimits,
    pub accepted_media: Vec<String>,
    pub audiences: Vec<VisibilityLevel>,
    pub readiness: ProviderReadiness,
    pub reason_codes: Vec<String>,
    pub operations: Vec<ProviderOperationCapability>,
    pub operator_diagnostics: Option<OperatorDiagnostics>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCatalogResponse {
    pub product_code: ManifestProductCode,
    pub providers: Vec<ProviderCapabilitySummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDetailResponse {
    pub provider: ProviderCapabilitySummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateApplicationRequest {
    pub provider: TargetProviderSlug,
    pub label: LabelString,
    pub registration_mode: RegistrationMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_url: Option<String>,
    pub client_id: NonEmptyString,
    pub client_secret: NonEmptyString,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateApplicationRequest {
    pub label: LabelString,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RotateApplicationRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<NonEmptyString>,
    pub client_secret: NonEmptyString,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationSummary {
    pub id: ApplicationId,
    pub provider: TargetProviderSlug,
    pub label: String,
    pub registration_mode: RegistrationMode,
    pub version: u64,
    pub callback_url: String,
    pub bound_connection_count: u64,
    pub created_at: IsoTimestamp,
    pub updated_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationListResponse {
    pub items: Vec<ApplicationSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplicationDeletionResult {
    pub id: ApplicationId,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateConnectionRequest {
    pub provider: TargetProviderSlug,
    pub registration_mode: RegistrationMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<ApplicationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_url: Option<String>,
    pub requested_scopes: Vec<String>,
    pub return_path: LocalReturnPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateConnectionRequest {
    pub display_label: LabelString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_creator_ids: Option<Vec<CreatorId>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReauthorizeConnectionRequest {
    pub requested_scopes: Vec<String>,
    pub return_path: LocalReturnPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_id: Option<ApplicationId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionSummary {
    pub id: ConnectionId,
    pub provider: TargetProviderSlug,
    pub registration_mode: RegistrationMode,
    pub health: ConnectionHealth,
    pub remote_subject_id: String,
    pub remote_handle: Option<String>,
    pub granted_scopes: Vec<String>,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_at: Option<IsoTimestamp>,
    pub updated_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionDetail {
    pub connection: ConnectionSummary,
    pub application_id: Option<ApplicationId>,
    pub shared_creator_count: u64,
    pub remediation: Vec<ConnectionRemediation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionListResponse {
    pub items: Vec<ConnectionSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionAuthorizationChallenge {
    pub attempt_id: AttemptId,
    pub provider: TargetProviderSlug,
    pub authorization_url: String,
    pub expires_at: IsoTimestamp,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DisconnectResult {
    pub connection_id: ConnectionId,
    pub fenced: bool,
    pub revocation_job_id: Option<JobId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DestinationSummary {
    pub id: DestinationId,
    pub kind: String,
    pub label: String,
    pub audiences: Vec<VisibilityLevel>,
    pub supported_operations: Vec<String>,
    pub requires_org_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DestinationListResponse {
    pub items: Vec<DestinationSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartInventorySnapshotRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_id: Option<DestinationId>,
    pub max_items: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventorySnapshotSummary {
    pub id: InventoryId,
    pub connection_id: ConnectionId,
    pub status: JobState,
    pub item_count: u64,
    pub created_at: IsoTimestamp,
}

pub type InventorySummary = InventorySnapshotSummary;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventorySnapshotListResponse {
    pub items: Vec<InventorySnapshotSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventoryItemSummary {
    pub id: InventoryItemId,
    pub remote_id: String,
    pub kind: String,
    pub title: String,
    pub remote_revision: String,
    pub import_mode: ImportMode,
}

pub type InventoryItem = InventoryItemSummary;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InventoryItemListResponse {
    pub items: Vec<InventoryItemSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportItemSelection {
    pub item_id: InventoryItemId,
    pub remote_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportInventoryItemsRequest {
    pub inventory_id: InventoryId,
    pub items: NonEmptyVec<ImportItemSelection>,
    pub import_mode: ImportMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewDetail {
    pub id: PreviewId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub digest: String,
    pub audience: VisibilityLevel,
    pub limits: ProviderLimits,
    pub expires_at: IsoTimestamp,
    pub warnings: Vec<String>,
    pub missing_permissions: Vec<String>,
    pub requires_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<ApprovalId>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovePreviewRequest {
    pub digest: NonEmptyString,
    pub organization_id: Option<OrganizationId>,
    pub work_revision: NonEmptyString,
    pub application_id: Option<ApplicationId>,
    pub audience: VisibilityLevel,
    pub destination_id: DestinationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRecord {
    pub id: ApprovalId,
    pub preview_id: PreviewId,
    pub digest: String,
    pub organization_id: Option<OrganizationId>,
    pub work_id: WorkId,
    pub work_revision: String,
    pub application_id: Option<ApplicationId>,
    pub destination_id: DestinationId,
    pub audience: VisibilityLevel,
    pub approved_by: ActorId,
    pub approved_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitOperationRequest {
    pub preview_id: PreviewId,
    pub digest: NonEmptyString,
    pub intent: OperationIntent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<ApprovalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperationSubmissionResponse {
    pub job_id: JobId,
    pub state: JobState,
    pub operation_id: OperationId,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperationListResponse {
    pub items: Vec<OperationSubmissionResponse>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobAcceptedResponse {
    pub job_id: JobId,
    pub state: JobState,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobControlRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobDetail {
    pub job_id: JobId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub state: JobState,
    pub remote_state: RemoteState,
    pub last_outcome: Option<StepOutcomeKind>,
    pub revision: u64,
    pub receipt_id: Option<ReceiptId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_error: Option<IntegrationError>,
    pub next_action: Option<String>,
    pub updated_at: IsoTimestamp,
}

pub type JobSummary = JobDetail;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobListResponse {
    pub items: Vec<JobDetail>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptDetail {
    pub id: ReceiptId,
    pub provider: TargetProviderSlug,
    pub operation: String,
    pub remote_id: String,
    pub remote_version: Option<String>,
    pub observed_remote_state: RemoteState,
    pub observed_visibility: VisibilityLevel,
    pub verified_at: IsoTimestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityEventSummary {
    pub id: EventId,
    pub connection_id: ConnectionId,
    pub event_type: String,
    pub occurred_at: IsoTimestamp,
    pub summary: String,
}

pub type ActivityEntry = ActivityEventSummary;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityEventListResponse {
    pub items: Vec<ActivityEventSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthCallbackPostPayload {
    pub state: NonEmptyString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookIngressAck {
    pub accepted: bool,
    pub deduplicated: bool,
    pub delivery_id: DeliveryId,
    pub received_at: IsoTimestamp,
}
