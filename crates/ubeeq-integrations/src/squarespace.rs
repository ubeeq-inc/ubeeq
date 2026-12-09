use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "squarespace";
const SQSP_API_ORIGIN: &str = "https://api.squarespace.com/1.0";

pub const SQUARESPACE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::SourceMigration,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct SqspOrdersEnvelope {
    result: Vec<SquarespaceOrder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SquarespaceOrder {
    pub id: String,
    #[serde(rename = "orderNumber")]
    pub order_number: Option<String>,
    #[serde(rename = "fulfillmentStatus")]
    pub fulfillment_status: Option<String>,
}

/// Verifies Squarespace `Squarespace-Signature` (hex HMAC-SHA256) in constant time.
pub fn verify_squarespace_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in Squarespace-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Squarespace webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct SquarespaceClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl SquarespaceClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: SQSP_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn list_orders(&self) -> Result<Vec<SquarespaceOrder>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/commerce/orders", self.api_origin),
        )
        .with_bearer_auth(&self.api_key)
        .with_header("user-agent", "ubeeq-integrations/0.1");
        let env: SqspOrdersEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.result)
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
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn lists_orders_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "result": [{ "id": "sq1", "orderNumber": "1001", "fulfillmentStatus": "PENDING" }]
        }))]));
        let client = SquarespaceClient::new("sqsp-key", mock).unwrap();
        assert_eq!(client.list_orders().await.unwrap()[0].id, "sq1");

        let body = br#"{"topic":"order.create"}"#;
        let sig = hex_encode(&hmac_sha256(b"sqsp-sec", body));
        assert!(verify_squarespace_webhook_signature("sqsp-sec", &sig, body).is_ok());
        assert!(verify_squarespace_webhook_signature("bad", &sig, body).is_err());
    }
}
