//! Brand-neutral durable integration runtime, policy engine, crypto/custody,
//! network boundary, media quarantine, worker state machine, and HTTP-contract service.
//!
//! Runtime-agnostic (`BoxFuture`) with zero AWS Lambda, AWS SDK, HTTP client,
//! async runtime, or commercial billing dependencies.

pub mod crypto;
pub mod media;
pub mod memory_store;
pub mod network;
pub mod policy;
pub mod ports;
pub mod records;
pub mod service;
pub mod state_machine;
pub mod worker;

pub use crypto::{
    CryptoError, LocalAesSecretVault, canonical_json_sha256, compute_pkce_s256_challenge,
    constant_time_eq, decrypt_v1_envelope, encrypt_v1_envelope, generate_pkce_verifier,
    generate_random_token_b64url, redact_sensitive_text, verify_hmac_sha256,
};
pub use media::{
    InMemoryMediaStore, QuarantineImportInput, authorize_outbound_media, verify_and_stage_import,
};
pub use memory_store::{
    CrashHook, CrashPoint, DeterministicClock, InMemoryAuthority, InMemoryPersistenceStore,
    InMemoryTelemetry, LocalRuntimeStore, MockOutboundHttpPort, SystemClock,
};
pub use network::{AllowedHostPolicy, AuthorizedHttpBridge, validate_outbound_url};
pub use policy::{
    evaluate_bp_brand_safety_policy, evaluate_execution_authority,
    evaluate_nf_adult_assurance_policy, evaluate_registration_policy,
    evaluate_shared_connection_change, verify_consent_callback_binding,
};
pub use ports::{
    ActorContext, AuthoritySnapshot, AuthorizedAssetMeta, ClockPort, HostAuthorityPort,
    HostMediaPort, HostPersistencePort, HostSecretPort, ManagedAppCredentials, MediaScanStatus,
    OutboundHttpPort, PersistenceWrite, SecretPayload, SecretReference, SecurityAlertKind,
    StagedMediaReceipt, TelemetryPort, TransitionTelemetryEvent, WorkAuthoritySnapshot,
    WriteCondition,
};
pub use records::*;
pub use service::{
    CreateConnectionOutcome, IntegrationService, OAuthCallbackInput, OAuthCallbackRedirect,
    ProviderRegistry, ServiceResponse, ServiceResult,
};
pub use state_machine::{
    apply_reconcile_outcome, apply_step_outcome, compute_retry_backoff_seconds,
    is_legal_transition, transition_job_state,
};
pub use worker::{
    WorkerContext, apply_membership_reversal, claim_and_execute_job, dispatch_outbox_tick,
    ingest_webhook, reconcile_uncertain_job, scan_and_run_due_jobs,
};
