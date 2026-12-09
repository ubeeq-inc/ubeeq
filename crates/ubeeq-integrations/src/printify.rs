use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "printify";
const PRINTIFY_API_ORIGIN: &str = "https://api.printify.com/v1";

pub const PRINTIFY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrintifyShop {
    pub id: u64,
    pub title: String,
    pub sales_channel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrintifyProduct {
    pub id: String,
    pub title: String,
    pub visible: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
struct PrintifyProductsPage {
    data: Vec<PrintifyProduct>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrintifyOrder {
    pub id: String,
    pub external_id: Option<String>,
    pub status: Option<String>,
}

/// Verifies `X-Pfy-Signature` (`sha256=<hex>`) in constant time.
pub fn verify_printify_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .unwrap_or(signature_header.trim());
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Pfy-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "printify webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct PrintifyClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PrintifyClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: PRINTIFY_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_shops(&self) -> Result<Vec<PrintifyShop>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/shops.json", self.api_origin))
            .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_products(
        &self,
        shop_id: u64,
        limit: u8,
    ) -> Result<Vec<PrintifyProduct>, IntegrationError> {
        let clamped = limit.clamp(1, 50);
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/shops/{shop_id}/products.json?limit={clamped}",
                self.api_origin
            ),
        )
        .with_bearer_auth(&self.access_token);
        let page: PrintifyProductsPage = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(page.data)
    }

    pub async fn submit_order(
        &self,
        shop_id: u64,
        order_payload: &serde_json::Value,
    ) -> Result<PrintifyOrder, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/shops/{shop_id}/orders.json", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, order_payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_order(
        &self,
        shop_id: u64,
        order_id: &str,
    ) -> Result<PrintifyOrder, IntegrationError> {
        let id = require_non_empty(PROVIDER, "order_id", order_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/shops/{shop_id}/orders/{id}.json", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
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
    async fn lists_shops_products_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!([{ "id": 1, "title": "Studio Shop", "sales_channel": "custom_integration" }]),
            ),
            HttpResponse::json_ok(
                json!({ "data": [{ "id": "pr-1", "title": "Poster", "visible": true }] }),
            ),
        ]));
        let client = PrintifyClient::new("pfy-tok", mock).unwrap();
        let shops = client.list_shops().await.unwrap();
        assert_eq!(shops[0].id, 1);
        let products = client.list_products(1, 20).await.unwrap();
        assert_eq!(products[0].id, "pr-1");

        let body = br#"{"type":"order:shipped"}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"pfy-sec", body)));
        assert!(verify_printify_webhook_signature("pfy-sec", &sig, body).is_ok());
        assert!(verify_printify_webhook_signature("wrong", &sig, body).is_err());
    }
}
