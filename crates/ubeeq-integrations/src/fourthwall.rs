use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hmac_sha256, parse_retry_after_seconds, require_non_empty,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "fourthwall";
const FOURTHWALL_API_ORIGIN: &str = "https://api.fourthwall.com/open-api/v1.0";

pub const FOURTHWALL_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct FourthwallResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FourthwallProduct {
    pub id: String,
    pub name: String,
    pub slug: Option<String>,
    pub state: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FourthwallOrder {
    pub id: String,
    pub status: Option<String>,
    pub email: Option<String>,
}

/// Verifies Fourthwall `X-Fourthwall-Hmac-SHA256` (base64 HMAC-SHA256) in constant time.
pub fn verify_fourthwall_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = BASE64.decode(signature_header.trim()).map_err(|_| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid base64 in X-Fourthwall-Hmac-SHA256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Fourthwall webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct FourthwallClient {
    api_origin: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl FourthwallClient {
    pub fn new(
        username: &str,
        password: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let u = require_non_empty(PROVIDER, "username", username)?;
        let p = require_non_empty(PROVIDER, "password", password)?;
        Ok(Self {
            api_origin: FOURTHWALL_API_ORIGIN.to_string(),
            auth_header: format!("Basic {}", BASE64.encode(format!("{u}:{p}"))),
            transport,
        })
    }

    pub async fn list_products(&self) -> Result<Vec<FourthwallProduct>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/products", self.api_origin))
            .with_header("authorization", self.auth_header.clone());
        let env: FourthwallResults<FourthwallProduct> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn list_orders(&self) -> Result<Vec<FourthwallOrder>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/order", self.api_origin))
            .with_header("authorization", self.auth_header.clone());
        let env: FourthwallResults<FourthwallOrder> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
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
    async fn lists_products_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "results": [{ "id": "fw1", "name": "Hoodie", "slug": "hoodie" }]
        }))]));
        let client = FourthwallClient::new("user", "pass", mock).unwrap();
        assert_eq!(client.list_products().await.unwrap()[0].id, "fw1");

        let body = br#"{"type":"ORDER_PLACED"}"#;
        let sig = BASE64.encode(hmac_sha256(b"fw-sec", body));
        assert!(verify_fourthwall_webhook_signature("fw-sec", &sig, body).is_ok());
        assert!(verify_fourthwall_webhook_signature("bad", &sig, body).is_err());
    }
}
