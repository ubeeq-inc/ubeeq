use crate::common::{
    ConnectionModel, CredentialCustody, IntegrationCapability, IntegrationDefinition,
    IntegrationError, IntegrationErrorKind, OwnerModel, constant_time_eq, require_non_empty,
};
use serde::{Deserialize, Serialize};

const PROVIDER: &str = "kofi";

pub const KOFI_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KofiShopItem {
    pub direct_link_code: Option<String>,
    pub variation_name: Option<String>,
    #[serde(default)]
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KofiWebhookEvent {
    pub verification_token: String,
    pub message_id: String,
    pub timestamp: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub from_name: Option<String>,
    pub message: Option<String>,
    pub amount: String,
    pub currency: String,
    pub email: Option<String>,
    #[serde(default)]
    pub is_subscription_payment: bool,
    #[serde(default)]
    pub is_first_subscription_payment: bool,
    pub tier_name: Option<String>,
    pub kofi_transaction_id: String,
    #[serde(default)]
    pub shop_items: Option<Vec<KofiShopItem>>,
}

/// Parses and verifies a Ko-fi webhook JSON payload (either raw JSON or `data=<json>` form value)
/// using constant-time `verification_token` comparison.
pub fn parse_and_verify_kofi_webhook(
    expected_verification_token: &str,
    json_payload: &str,
) -> Result<KofiWebhookEvent, IntegrationError> {
    let expected = require_non_empty(
        PROVIDER,
        "expected_verification_token",
        expected_verification_token,
    )?;
    let event: KofiWebhookEvent = serde_json::from_str(json_payload).map_err(|e| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::Validation,
            Some(400),
            format!("invalid Ko-fi webhook JSON: {e}"),
        )
    })?;
    if !constant_time_eq(expected.as_bytes(), event.verification_token.as_bytes()) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Ko-fi verification_token mismatch",
        ));
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_verifies_kofi_webhook_event() {
        let payload = r#"{
            "verification_token": "tok-abc",
            "message_id": "msg-1",
            "timestamp": "2026-11-30T12:00:00Z",
            "type": "Subscription",
            "from_name": "Supporter",
            "message": "Love your work",
            "amount": "5.00",
            "currency": "USD",
            "email": "supporter@example.com",
            "is_subscription_payment": true,
            "is_first_subscription_payment": true,
            "tier_name": "Gold",
            "kofi_transaction_id": "tx-99"
        }"#;

        let ev = parse_and_verify_kofi_webhook("tok-abc", payload).unwrap();
        assert_eq!(ev.event_type, "Subscription");
        assert!(ev.is_subscription_payment);
        assert!(parse_and_verify_kofi_webhook("wrong-tok", payload).is_err());
    }
}
