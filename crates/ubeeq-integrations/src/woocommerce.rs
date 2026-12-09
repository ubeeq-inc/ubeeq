use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hmac_sha256, parse_retry_after_seconds, require_non_empty,
    validate_self_hosted_origin,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "woocommerce";

pub const WOOCOMMERCE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WooProduct {
    pub id: u64,
    pub name: String,
    pub slug: Option<String>,
    pub status: Option<String>,
    pub regular_price: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateWooProductRequest {
    pub name: String,
    #[serde(rename = "type")]
    pub product_type: String,
    pub regular_price: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloadable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WooOrder {
    pub id: u64,
    pub status: String,
    pub currency: String,
    pub total: String,
}

/// Verifies `X-WC-Webhook-Signature` (base64 HMAC-SHA256) in constant time.
pub fn verify_woocommerce_webhook_signature(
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
            "invalid base64 in X-WC-Webhook-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "woocommerce webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct WooCommerceClient {
    base_url: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl WooCommerceClient {
    pub fn new(
        store_url: &str,
        consumer_key: &str,
        consumer_secret: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, store_url, allow_insecure_http)?;
        let ck = require_non_empty(PROVIDER, "consumer_key", consumer_key)?;
        let cs = require_non_empty(PROVIDER, "consumer_secret", consumer_secret)?;
        let encoded = BASE64.encode(format!("{ck}:{cs}"));
        Ok(Self {
            base_url: origin,
            auth_header: format!("Basic {encoded}"),
            transport,
        })
    }

    pub async fn list_products(
        &self,
        page: u32,
        per_page: u8,
    ) -> Result<Vec<WooProduct>, IntegrationError> {
        let clamped = per_page.clamp(1, 100);
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/wp-json/wc/v3/products?page={}&per_page={clamped}",
                self.base_url,
                page.max(1)
            ),
        )
        .with_header("authorization", self.auth_header.clone());
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_product(
        &self,
        payload: &CreateWooProductRequest,
    ) -> Result<WooProduct, IntegrationError> {
        require_non_empty(PROVIDER, "name", &payload.name)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/wp-json/wc/v3/products", self.base_url),
        )
        .with_header("authorization", self.auth_header.clone())
        .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_product(
        &self,
        product_id: u64,
        force: bool,
    ) -> Result<WooProduct, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!(
                "{}/wp-json/wc/v3/products/{product_id}?force={force}",
                self.base_url
            ),
        )
        .with_header("authorization", self.auth_header.clone());
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_orders(&self, per_page: u8) -> Result<Vec<WooOrder>, IntegrationError> {
        let clamped = per_page.clamp(1, 100);
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/wp-json/wc/v3/orders?per_page={clamped}", self.base_url),
        )
        .with_header("authorization", self.auth_header.clone());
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
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn creates_product_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": 50, "name": "Zine PDF", "slug": "zine-pdf", "status": "publish", "regular_price": "12.00"
        }))]));
        let client = WooCommerceClient::new(
            "https://shop.creator.example",
            "ck_123",
            "cs_456",
            false,
            mock,
        )
        .unwrap();
        let prod = client
            .create_product(&CreateWooProductRequest {
                name: "Zine PDF".into(),
                product_type: "simple".into(),
                regular_price: "12.00".into(),
                description: None,
                status: Some("publish".into()),
                downloadable: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(prod.id, 50);

        let body = br#"{"id":50}"#;
        let sig = BASE64.encode(hmac_sha256(b"wc-sec", body));
        assert!(verify_woocommerce_webhook_signature("wc-sec", &sig, body).is_ok());
        assert!(verify_woocommerce_webhook_signature("bad", &sig, body).is_err());
    }
}
