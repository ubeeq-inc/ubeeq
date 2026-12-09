//! Neutral port contracts for merchant-underwritten high-risk payment & payout rails
//! (CCBill, Segpay, Paxum) and NDA-gated safety/hash-matching services
//! (Thorn Safer, Microsoft PhotoDNA, StopNCII.org).
//!
//! Concrete proprietary implementations and credentials live in downstream commercial
//! repositories, keeping public Ubeeq brand-neutral and self-hostable.

use crate::common::{
    BoxFuture, ConnectionModel, CredentialCustody, IntegrationCapability, IntegrationDefinition,
    IntegrationError, OwnerModel,
};
use serde::{Deserialize, Serialize};

pub const CCBILL_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "ccbill",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

pub const SEGPAY_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "segpay",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

pub const PAXUM_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "paxum",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

pub const THORN_SAFER_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "thorn_safer",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

pub const PHOTODNA_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "microsoft_photodna",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

pub const STOPNCII_PORT: IntegrationDefinition = IntegrationDefinition {
    id: "stopncii",
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HighRiskCheckoutRequest {
    pub idempotency_key: String,
    pub creator_id: String,
    pub amount_minor_units: i64,
    pub currency: String,
    pub return_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HighRiskCheckoutSession {
    pub provider_id: String,
    pub checkout_id: String,
    pub checkout_url: String,
}

pub trait HighRiskPaymentPort: Send + Sync {
    fn definition(&self) -> &'static IntegrationDefinition;
    fn create_checkout(
        &self,
        request: HighRiskCheckoutRequest,
    ) -> BoxFuture<'_, Result<HighRiskCheckoutSession, IntegrationError>>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatorPayoutRequest {
    pub idempotency_key: String,
    pub creator_id: String,
    pub destination_ref: String,
    pub amount_minor_units: i64,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatorPayoutReceipt {
    pub provider_id: String,
    pub payout_id: String,
    pub status: String,
}

pub trait CreatorPayoutRailPort: Send + Sync {
    fn definition(&self) -> &'static IntegrationDefinition;
    fn submit_payout(
        &self,
        request: CreatorPayoutRequest,
    ) -> BoxFuture<'_, Result<CreatorPayoutReceipt, IntegrationError>>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SafetyHashVerdict {
    NoMatch,
    MatchedHold,
    IndeterminateHold,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SafetyHashCheckResult {
    pub provider_id: String,
    pub asset_sha256: String,
    pub verdict: SafetyHashVerdict,
    pub evidence_ref: Option<String>,
}

pub trait MediaSafetyHashPort: Send + Sync {
    fn definition(&self) -> &'static IntegrationDefinition;
    fn check_media_hash(
        &self,
        asset_sha256: &str,
        perceptual_hash: Option<&str>,
    ) -> BoxFuture<'_, Result<SafetyHashCheckResult, IntegrationError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubSafetyPort;
    impl MediaSafetyHashPort for StubSafetyPort {
        fn definition(&self) -> &'static IntegrationDefinition {
            &THORN_SAFER_PORT
        }
        fn check_media_hash(
            &self,
            asset_sha256: &str,
            _perceptual_hash: Option<&str>,
        ) -> BoxFuture<'_, Result<SafetyHashCheckResult, IntegrationError>> {
            let sha = asset_sha256.to_string();
            Box::pin(async move {
                Ok(SafetyHashCheckResult {
                    provider_id: THORN_SAFER_PORT.id.to_string(),
                    asset_sha256: sha,
                    verdict: SafetyHashVerdict::NoMatch,
                    evidence_ref: None,
                })
            })
        }
    }

    #[tokio::test]
    async fn commercial_port_definitions_and_safety_trait_contract() {
        assert_eq!(CCBILL_PORT.id, "ccbill");
        assert_eq!(SEGPAY_PORT.id, "segpay");
        assert_eq!(PAXUM_PORT.id, "paxum");
        assert_eq!(PHOTODNA_PORT.id, "microsoft_photodna");
        assert_eq!(STOPNCII_PORT.id, "stopncii");

        let port = StubSafetyPort;
        let res = port.check_media_hash("abc123", None).await.unwrap();
        assert_eq!(res.verdict, SafetyHashVerdict::NoMatch);
    }
}
