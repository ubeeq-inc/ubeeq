use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "gumroad";
const GUMROAD_API_ORIGIN: &str = "https://api.gumroad.com/v2";

pub const GUMROAD_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::SourceMigration,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct GumroadProductsEnvelope {
    success: bool,
    #[serde(default)]
    products: Vec<GumroadProduct>,
    message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GumroadSalesEnvelope {
    success: bool,
    #[serde(default)]
    sales: Vec<GumroadSale>,
    next_page_key: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GumroadLicenseEnvelope {
    success: bool,
    #[serde(default)]
    uses: u64,
    purchase: Option<GumroadSale>,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GumroadProduct {
    pub id: String,
    pub name: String,
    pub short_url: Option<String>,
    pub price: Option<i64>,
    pub currency: Option<String>,
    #[serde(default)]
    pub published: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GumroadSale {
    pub id: String,
    pub email: Option<String>,
    pub product_id: Option<String>,
    pub product_name: Option<String>,
    pub price: Option<i64>,
    #[serde(default)]
    pub refunded: bool,
    #[serde(default)]
    pub disputed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GumroadSalesPage {
    pub sales: Vec<GumroadSale>,
    pub next_page_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GumroadLicenseVerification {
    pub uses: u64,
    pub purchase: Option<GumroadSale>,
}

#[derive(Clone)]
pub struct GumroadClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl GumroadClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: GUMROAD_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_products(&self) -> Result<Vec<GumroadProduct>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/products", self.api_origin))
            .with_bearer_auth(&self.access_token);
        let env: GumroadProductsEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        if !env.success {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                env.message.unwrap_or_else(|| "gumroad error".into()),
            ));
        }
        Ok(env.products)
    }

    pub async fn list_sales(
        &self,
        page_key: Option<&str>,
    ) -> Result<GumroadSalesPage, IntegrationError> {
        let mut url = format!("{}/sales", self.api_origin);
        if let Some(pk) = page_key.filter(|k| !k.trim().is_empty()) {
            url.push_str(&format!("?page_key={pk}"));
        }
        let req = HttpRequest::new(HttpMethod::Get, url).with_bearer_auth(&self.access_token);
        let env: GumroadSalesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        if !env.success {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                env.message.unwrap_or_else(|| "gumroad error".into()),
            ));
        }
        Ok(GumroadSalesPage {
            sales: env.sales,
            next_page_key: env.next_page_key,
        })
    }

    pub async fn verify_license(
        &self,
        product_id: &str,
        license_key: &str,
        increment_uses_count: bool,
    ) -> Result<GumroadLicenseVerification, IntegrationError> {
        let pid = require_non_empty(PROVIDER, "product_id", product_id)?;
        let lk = require_non_empty(PROVIDER, "license_key", license_key)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/licenses/verify", self.api_origin),
        )
        .with_form_body(&[
            ("product_id", pid),
            ("license_key", lk),
            (
                "increment_uses_count",
                if increment_uses_count {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
        ]);
        let env: GumroadLicenseEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        if !env.success {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::NotFound,
                Some(404),
                env.message.unwrap_or_else(|| "invalid license key".into()),
            ));
        }
        Ok(GumroadLicenseVerification {
            uses: env.uses,
            purchase: env.purchase,
        })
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
    async fn lists_products_sales_and_verifies_license() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "success": true,
                "products": [{ "id": "p1", "name": "Art Pack", "price": 1500, "currency": "usd", "published": true }]
            })),
            HttpResponse::json_ok(json!({
                "success": true,
                "sales": [{ "id": "s1", "email": "buyer@example.com", "product_id": "p1", "price": 1500 }],
                "next_page_key": "cursor-2"
            })),
            HttpResponse::json_ok(json!({
                "success": true,
                "uses": 2,
                "purchase": { "id": "s1", "email": "buyer@example.com", "product_id": "p1" }
            })),
        ]));
        let client = GumroadClient::new("gr-token", mock).unwrap();
        let products = client.list_products().await.unwrap();
        assert_eq!(products[0].id, "p1");
        let page = client.list_sales(None).await.unwrap();
        assert_eq!(page.next_page_key.as_deref(), Some("cursor-2"));
        let lic = client.verify_license("p1", "KEY-123", false).await.unwrap();
        assert_eq!(lic.uses, 2);
    }
}
