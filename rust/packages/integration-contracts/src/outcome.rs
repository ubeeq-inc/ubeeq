use crate::enums::{RemoteState, StepOutcomeKind, VisibilityLevel};
use crate::error::IntegrationError;
use crate::ids::{IsoTimestamp, NonEmptyString};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptDisposition {
    Succeeded,
    HandedOff,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionReceiptDraft {
    pub remote_id: String,
    pub remote_version: Option<String>,
    pub observed_remote_state: RemoteState,
    pub observed_visibility: VisibilityLevel,
    pub verified_at: IsoTimestamp,
    pub disposition: ReceiptDisposition,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provenance: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepCheckpoint {
    pub stage: NonEmptyString,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded_offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_confirmed_item: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconciliationHint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_idempotency_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_confirmed_offset: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepOutcome {
    CompletedWithReceipt {
        receipt: ExecutionReceiptDraft,
    },
    ContinueWithCheckpoint {
        checkpoint: StepCheckpoint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_due_after_seconds: Option<u64>,
    },
    RetryAfter {
        retry_after_seconds: u64,
        reason_code: NonEmptyString,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkpoint: Option<StepCheckpoint>,
    },
    ReconnectRequired {
        reason_code: NonEmptyString,
        message: String,
        #[serde(default)]
        missing_scopes: Vec<String>,
    },
    PolicyBlocked {
        reason_code: NonEmptyString,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remediation: Option<String>,
    },
    UncertainOutcome {
        reason_code: NonEmptyString,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reconciliation_hint: Option<ReconciliationHint>,
    },
    TerminalFailure {
        error: IntegrationError,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observed_remote_state: Option<RemoteState>,
    },
}

impl StepOutcome {
    pub const fn kind(&self) -> StepOutcomeKind {
        match self {
            Self::CompletedWithReceipt { .. } => StepOutcomeKind::CompletedWithReceipt,
            Self::ContinueWithCheckpoint { .. } => StepOutcomeKind::ContinueWithCheckpoint,
            Self::RetryAfter { .. } => StepOutcomeKind::RetryAfter,
            Self::ReconnectRequired { .. } => StepOutcomeKind::ReconnectRequired,
            Self::PolicyBlocked { .. } => StepOutcomeKind::PolicyBlocked,
            Self::UncertainOutcome { .. } => StepOutcomeKind::UncertainOutcome,
            Self::TerminalFailure { .. } => StepOutcomeKind::TerminalFailure,
        }
    }
}
