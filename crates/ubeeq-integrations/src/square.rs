use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hmac_sha256, parse_retry_after_seconds, require_non_empty,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "square";
const SQUARE_LIVE_ORIGIN: &str = "https://connect.squareup.com/v2";
const SQUARE_SANDBOX_ORIGIN: &str = "https://connect.squareupsandbox.com/v2";

pub const SQUARE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct SquarePaymentEnvelope {
    payment: SquarePayment,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SquarePayment {
    pub id: String,
    pub status: Option<String>,
    pub order_id: Option<String>,
}

/// Verifies Square `x-square-hmacsha256-signature` (`HMAC-SHA256(notification_url + body)`) in constant time.
pub fn verify_square_webhook_signature(
    signature_key: &str,
    notification_url: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let key = require_non_empty(PROVIDER, "signature_key", signature_key)?;
    let provided = BASE64.decode(signature_header.trim()).map_err(|_| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid base64 in Square webhook signature",
        )
    })?;
    let mut payload = notification_url.trim().as_bytes().to_vec();
    payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(key.as_bytes(), &payload);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Square webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct SquareClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl SquareClient {
    pub fn new(
        access_token: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: if sandbox {
                SQUARE_SANDBOX_ORIGIN.to_string()
            } else {
                SQUARE_LIVE_ORIGIN.to_string()
            },
            access_token: tok,
            transport,
        })
    }

    pub async fn create_payment(
        &self,
        source_id: &str,
        idempotency_key: &str,
        amount_minor: i64,
        currency: &str,
    ) -> Result<SquarePayment, IntegrationError> {
        let src = require_non_empty(PROVIDER, "source_id", source_id)?;
        let idem = require_non_empty(PROVIDER, "idempotency_key", idempotency_key)?;
        let curr = require_non_empty(PROVIDER, "currency", currency)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/payments", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(
                PROVIDER,
                &serde_json::json!({
                    "source_id": src,
                    "idempotency_key": idem,
                    "amount_money": { "amount": amount_minor, "currency": curr }
                }),
            )?;
        let env: SquarePaymentEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.payment)
    }

    async fn send_checked(&self, req: HttpRequest) -> Result<HttpResponse, IntegrationError> {
        let resp = self.transport.send(req).await?;
        if (200..300).contains(&resp.status) {
            return Ok(resp);
        }
        Err(IntegrationError::from_http_status(
            PROVIDER,
            resp.status,
            parse_retry_after_seconds(&resp.headers),
            resp.text(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn creates_payment_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "payment": { "id": "pay_1", "status": "COMPLETED", "order_id": "ord_1" }
        }))]));
        let client = SquareClient::new("sq-tok", true, mock).unwrap();
        let pay = client
            .create_payment("cnon:card-nonce-ok", "idem-sq-1", 2500, "USD")
            .await
            .unwrap();
        assert_eq!(pay.id, "pay_1");

        let url = "https://hooks.example/square";
        let body = br#"{"type":"payment.completed"}"#;
        let mut msg = url.as_bytes().to_vec();
        msg.extend_from_slice(body);
        let sig = BASE64.encode(hmac_sha256(b"sq-key", &msg));
        assert!(verify_square_webhook_signature("sq-key", url, &sig, body).is_ok());
        assert!(verify_square_webhook_signature("bad", url, &sig, body).is_err());
    }
}
