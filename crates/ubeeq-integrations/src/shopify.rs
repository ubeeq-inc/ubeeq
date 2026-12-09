use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hmac_sha256, parse_retry_after_seconds, require_non_empty,
    validate_public_https_origin,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "shopify";
const DEFAULT_API_VERSION: &str = "2025-01";

pub const SHOPIFY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct ShopifyProduct {
    pub id: u64,
    pub title: String,
    pub status: Option<String>,
    pub handle: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ShopifyProductsEnvelope {
    products: Vec<ShopifyProduct>,
}

#[derive(Debug, Clone, Deserialize)]
struct ShopifyProductEnvelope {
    product: ShopifyProduct,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateShopifyProductRequest {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Verifies `X-Shopify-Hmac-Sha256` (base64 HMAC-SHA256) in constant time.
pub fn verify_shopify_webhook_signature(
    webhook_secret: &str,
    hmac_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = BASE64.decode(hmac_header.trim()).map_err(|_| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid base64 in X-Shopify-Hmac-Sha256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "shopify webhook HMAC mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct ShopifyClient {
    origin: String,
    api_version: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ShopifyClient {
    pub fn new(
        store_url: &str,
        access_token: &str,
        api_version: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, store_url)?;
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        let version = api_version
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(DEFAULT_API_VERSION)
            .to_string();
        Ok(Self {
            origin,
            api_version: version,
            access_token: token,
            transport,
        })
    }

    fn admin_url(&self, path: &str) -> String {
        format!("{}/admin/api/{}/{path}", self.origin, self.api_version)
    }

    pub async fn list_products(&self, limit: u8) -> Result<Vec<ShopifyProduct>, IntegrationError> {
        let clamped = limit.clamp(1, 250);
        let req = HttpRequest::new(
            HttpMethod::Get,
            self.admin_url(&format!("products.json?limit={clamped}")),
        )
        .with_header("x-shopify-access-token", self.access_token.clone());
        let env: ShopifyProductsEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.products)
    }

    pub async fn create_product(
        &self,
        input: &CreateShopifyProductRequest,
    ) -> Result<ShopifyProduct, IntegrationError> {
        require_non_empty(PROVIDER, "title", &input.title)?;
        let req = HttpRequest::new(HttpMethod::Post, self.admin_url("products.json"))
            .with_header("x-shopify-access-token", self.access_token.clone())
            .with_json_body(PROVIDER, &serde_json::json!({ "product": input }))?;
        let env: ShopifyProductEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.product)
    }

    pub async fn delete_product(&self, product_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            self.admin_url(&format!("products/{product_id}.json")),
        )
        .with_header("x-shopify-access-token", self.access_token.clone());
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn graphql(
        &self,
        query: &str,
        variables: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, IntegrationError> {
        require_non_empty(PROVIDER, "query", query)?;
        let payload = serde_json::json!({ "query": query, "variables": variables });
        let req = HttpRequest::new(HttpMethod::Post, self.admin_url("graphql.json"))
            .with_header("x-shopify-access-token", self.access_token.clone())
            .with_json_body(PROVIDER, &payload)?;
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
    async fn manages_products_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "product": { "id": 101, "title": "Signed Print", "status": "active", "handle": "signed-print" }
        }))]));
        let client = ShopifyClient::new(
            "https://studio.myshopify.com",
            "shpat_fake",
            None,
            mock.clone(),
        )
        .unwrap();
        let prod = client
            .create_product(&CreateShopifyProductRequest {
                title: "Signed Print".into(),
                body_html: Some("<p>Limited edition</p>".into()),
                vendor: None,
                product_type: Some("Print".into()),
                status: Some("active".into()),
            })
            .await
            .unwrap();
        assert_eq!(prod.id, 101);

        let body = br#"{"id":999}"#;
        let sig = BASE64.encode(hmac_sha256(b"shop-secret", body));
        assert!(verify_shopify_webhook_signature("shop-secret", &sig, body).is_ok());
        assert!(verify_shopify_webhook_signature("wrong", &sig, body).is_err());
    }
}
