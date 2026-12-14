use crate::dto::{DestinationSummary, ImportItemSelection, ProviderLimits, ReceiptDetail};
use crate::enums::{
    ConnectionHealth, ImportMode, PriorityTier, ProductCode, RegistrationMode, RemoteState,
    TargetProviderSlug, VisibilityLevel,
};
use crate::error::IntegrationError;
use crate::ids::{
    ActorId, AssetId, CellId, ConnectionId, CreatorId, DestinationId, IsoTimestamp, NonEmptyString,
    RequestId, TenantId,
};
use crate::operations::{
    MembershipSyncOperationPayload, TaggedOperationName, TaggedOperationRequest,
};
use crate::outcome::{ReconciliationHint, StepCheckpoint, StepOutcome};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

/// `dyn`-compatible boxed future without external async-trait runtime dependencies.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
}

impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub timeout_ms: u64,
    pub max_response_bytes: usize,
    pub follow_redirects: bool,
    pub attach_connection_auth: bool,
}

impl ProviderHttpRequest {
    pub fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            timeout_ms: 15_000,
            max_response_bytes: 1024 * 1024,
            follow_redirects: false,
            attach_connection_auth: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    PolicyRejected {
        code: String,
        message: String,
    },
    Timeout {
        message: String,
    },
    ResponseTooLarge {
        max_bytes: usize,
    },
    RedirectBlocked {
        status: u16,
        location: Option<String>,
    },
    Network {
        message: String,
        retryable: bool,
    },
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PolicyRejected { code, message } => {
                write!(f, "transport policy rejected [{code}]: {message}")
            }
            Self::Timeout { message } => write!(f, "transport timeout: {message}"),
            Self::ResponseTooLarge { max_bytes } => {
                write!(f, "response exceeded max_response_bytes ({max_bytes})")
            }
            Self::RedirectBlocked { status, location } => {
                write!(
                    f,
                    "redirect blocked (status={status}, location={location:?})"
                )
            }
            Self::Network { message, .. } => write!(f, "network error: {message}"),
        }
    }
}

impl std::error::Error for TransportError {}

/// Narrow policy-checked HTTP transport passed to adapters.
///
/// Enforces allowed host policy, HTTPS, SSRF guards, no redirects, byte limits,
/// and runtime-managed credential injection so adapters cannot become generic HTTP proxies
/// or access raw secrets directly.
pub trait AuthorizedHttpPort: Send + Sync {
    fn execute<'a>(
        &'a self,
        request: ProviderHttpRequest,
    ) -> BoxFuture<'a, Result<ProviderHttpResponse, TransportError>>;
}

/// No-op HTTP port returning policy rejection (useful for pure unit tests).
pub struct RejectingAuthorizedHttpPort;

impl AuthorizedHttpPort for RejectingAuthorizedHttpPort {
    fn execute<'a>(
        &'a self,
        _request: ProviderHttpRequest,
    ) -> BoxFuture<'a, Result<ProviderHttpResponse, TransportError>> {
        Box::pin(async {
            Err(TransportError::PolicyRejected {
                code: "HTTP_NOT_CONFIGURED".to_string(),
                message: "AuthorizedHttpPort is not configured".to_string(),
            })
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationStrategy {
    ByRemoteId,
    ByTicketRef,
    ByProviderIdempotencyKey,
    ByUniqueFingerprint,
    ManualReviewOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryGuarantees {
    pub supports_provider_idempotency_key: bool,
    pub respects_retry_after: bool,
    pub max_safe_attempts: u32,
    pub supports_cooperative_cancel_boundaries: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDescriptor {
    pub provider: TargetProviderSlug,
    pub provider_id: &'static str,
    pub display_name: &'static str,
    pub priority: PriorityTier,
    pub supported_operations: Vec<TaggedOperationName>,
    pub registration_modes: Vec<RegistrationMode>,
    pub accepted_media: Vec<String>,
    pub limits: ProviderLimits,
    pub audiences: Vec<VisibilityLevel>,
    pub default_visibility: VisibilityLevel,
    pub scope_requirements: BTreeMap<String, Vec<String>>,
    pub retry_guarantees: RetryGuarantees,
    pub reconciliation_strategy: ReconciliationStrategy,
    pub allowed_hosts: Vec<String>,
    pub supports_custom_instance_url: bool,
}

pub struct ConnectionSetupContext<'a> {
    pub product_code: ProductCode,
    pub tenant_id: TenantId,
    pub creator_id: CreatorId,
    pub cell_id: CellId,
    pub registration_mode: RegistrationMode,
    pub actor_id: ActorId,
    pub correlation_id: RequestId,
    pub instance_url: Option<String>,
    pub callback_url: String,
    pub http: &'a dyn AuthorizedHttpPort,
}

pub struct AuthorizedStepContext<'a> {
    pub product_code: ProductCode,
    pub tenant_id: TenantId,
    pub creator_id: CreatorId,
    pub cell_id: CellId,
    pub connection_id: ConnectionId,
    pub registration_mode: RegistrationMode,
    pub instance_url: Option<String>,
    pub granted_scopes: Vec<String>,
    pub actor_id: ActorId,
    pub correlation_id: RequestId,
    pub attempt: u32,
    pub provider_idempotency_key: String,
    pub cancel_requested: bool,
    pub http: &'a dyn AuthorizedHttpPort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartAuthRequest {
    pub requested_scopes: Vec<String>,
    pub state_token: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub client_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationStartOutput {
    pub authorization_url: String,
    pub issuer: String,
    pub oauth1_request_token_secret: Option<String>,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackExchangeInput {
    pub code: Option<String>,
    pub oauth_verifier: Option<String>,
    pub code_verifier: Option<String>,
    pub oauth1_request_token_secret: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectCredentialInput {
    pub credential_secret: String,
    pub requested_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EstablishedGrant {
    pub issuer: String,
    pub installation_id: Option<String>,
    pub remote_subject_id: String,
    pub remote_handle: Option<String>,
    pub granted_scopes: Vec<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_secret: Option<String>,
    pub api_key: Option<String>,
    pub expires_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshedGrant {
    pub granted_scopes: Vec<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub expires_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInspection {
    pub health: ConnectionHealth,
    pub remote_subject_id: String,
    pub remote_handle: Option<String>,
    pub granted_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationOutcome {
    pub remote_revoked: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationPage {
    pub items: Vec<DestinationSummary>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryPageRequest {
    pub destination_id: Option<DestinationId>,
    pub cursor: Option<String>,
    pub max_items: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredInventoryItem {
    pub remote_id: String,
    pub remote_owner: String,
    pub object_kind: String,
    pub parent_remote_id: Option<String>,
    pub title: String,
    pub remote_revision: String,
    pub suggested_import_mode: ImportMode,
    pub tombstoned: bool,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySnapshotPage {
    pub items: Vec<DiscoveredInventoryItem>,
    pub next_cursor: Option<String>,
    pub watermark_at: Option<IsoTimestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRequest {
    pub asset_id: AssetId,
    pub asset_version: NonEmptyString,
    pub mime_type: String,
    pub size_bytes: u64,
    pub destination_id: DestinationId,
    pub title: Option<String>,
    pub visibility: VisibilityLevel,
    pub metadata: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MembershipTier {
    pub tier_id: String,
    pub label: String,
    pub active_member_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedGrantRevocationRequest {
    pub destination_id: DestinationId,
    pub remote_subscriber_id: String,
    pub source_campaign_id: String,
    pub source_member_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebhookChallengeQuery {
    pub params: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedProviderEvent {
    pub delivery_id: Option<String>,
    pub event_type: String,
    pub remote_id: Option<String>,
    pub remote_version: Option<String>,
    pub observed_remote_state: Option<RemoteState>,
    pub provider_revision: Option<u64>,
    pub occurred_at: IsoTimestamp,
    pub test_mode: bool,
    pub payload: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookVerificationResult {
    VerifiedEvents(Vec<NormalizedProviderEvent>),
    HintRequiresAuthenticatedRead {
        delivery_id: Option<String>,
        remote_id: Option<String>,
        test_mode: bool,
    },
}

pub trait QuarantineMediaSource: Send {
    fn size_bytes(&self) -> u64;
    fn mime_type(&self) -> &str;
    fn sha256(&self) -> &str;
    fn read_chunk<'a>(
        &'a mut self,
        offset: u64,
        max_len: usize,
    ) -> BoxFuture<'a, Result<Vec<u8>, IntegrationError>>;
}

pub trait QuarantineMediaSink: Send {
    fn write_chunk<'a>(
        &'a mut self,
        bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<(), IntegrationError>>;
    fn finalize_quarantine<'a>(
        &'a mut self,
        expected_mime: &'a str,
    ) -> BoxFuture<'a, Result<String, IntegrationError>>;
    fn abort_quarantine<'a>(&'a mut self) -> BoxFuture<'a, Result<(), IntegrationError>>;
}

pub trait ConnectionAdapter: Send + Sync {
    fn start_authorization<'a>(
        &'a self,
        ctx: &'a ConnectionSetupContext<'a>,
        req: &'a StartAuthRequest,
    ) -> BoxFuture<'a, Result<AuthorizationStartOutput, IntegrationError>>;

    fn exchange_callback<'a>(
        &'a self,
        ctx: &'a ConnectionSetupContext<'a>,
        req: &'a CallbackExchangeInput,
    ) -> BoxFuture<'a, Result<EstablishedGrant, IntegrationError>>;

    fn verify_direct_credential<'a>(
        &'a self,
        ctx: &'a ConnectionSetupContext<'a>,
        req: &'a DirectCredentialInput,
    ) -> BoxFuture<'a, Result<EstablishedGrant, IntegrationError>>;

    fn refresh_grant<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<RefreshedGrant, IntegrationError>>;

    fn inspect_connection<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<ConnectionInspection, IntegrationError>>;

    fn revoke_grant<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
    ) -> BoxFuture<'a, Result<RevocationOutcome, IntegrationError>>;

    fn list_destinations<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        cursor: Option<&'a str>,
        limit: u32,
    ) -> BoxFuture<'a, Result<DestinationPage, IntegrationError>>;
}

pub trait InventoryAdapter: Send + Sync {
    fn snapshot_page<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        req: &'a InventoryPageRequest,
    ) -> BoxFuture<'a, Result<InventorySnapshotPage, IntegrationError>>;

    fn import_item<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        item: &'a ImportItemSelection,
        mode: ImportMode,
        media_sink: &'a mut dyn QuarantineMediaSink,
    ) -> BoxFuture<'a, StepOutcome>;
}

pub trait TransferAdapter: Send + Sync {
    fn transfer_step<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        req: &'a TransferRequest,
        media_source: &'a mut dyn QuarantineMediaSource,
        checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome>;

    fn query_transfer_progress<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        ticket_ref: &'a str,
    ) -> BoxFuture<'a, StepOutcome>;
}

pub trait PublicationAdapter: Send + Sync {
    fn execute_step<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        op: &'a TaggedOperationRequest,
        checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome>;

    fn reconcile_step<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        op: &'a TaggedOperationRequest,
        hint: Option<&'a ReconciliationHint>,
        checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome>;
}

pub trait MembershipAdapter: Send + Sync {
    fn list_tiers<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        destination_id: &'a DestinationId,
    ) -> BoxFuture<'a, Result<Vec<MembershipTier>, IntegrationError>>;

    fn sync_membership_step<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        req: &'a MembershipSyncOperationPayload,
        checkpoint: Option<&'a StepCheckpoint>,
    ) -> BoxFuture<'a, StepOutcome>;

    fn revoke_derived_grant<'a>(
        &'a self,
        ctx: &'a AuthorizedStepContext<'a>,
        req: &'a DerivedGrantRevocationRequest,
    ) -> BoxFuture<'a, StepOutcome>;
}

pub trait EventAdapter: Send + Sync {
    fn verify_challenge(&self, query: &WebhookChallengeQuery) -> Result<String, IntegrationError>;

    fn verify_and_parse_webhook(
        &self,
        raw_bytes: &[u8],
        headers: &BTreeMap<String, String>,
        installation_secret: &[u8],
    ) -> Result<WebhookVerificationResult, IntegrationError>;

    fn is_echo_of_receipt(
        &self,
        event: &NormalizedProviderEvent,
        known_receipt: &ReceiptDetail,
    ) -> bool;
}

pub trait IntegrationProvider: Send + Sync {
    fn descriptor(&self) -> &ProviderDescriptor;

    fn connection(&self) -> Option<&dyn ConnectionAdapter> {
        None
    }

    fn inventory(&self) -> Option<&dyn InventoryAdapter> {
        None
    }

    fn transfer(&self) -> Option<&dyn TransferAdapter> {
        None
    }

    fn publication(&self) -> Option<&dyn PublicationAdapter> {
        None
    }

    fn membership(&self) -> Option<&dyn MembershipAdapter> {
        None
    }

    fn events(&self) -> Option<&dyn EventAdapter> {
        None
    }
}
