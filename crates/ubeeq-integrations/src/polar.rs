use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "polar";
const POLAR_LIVE_ORIGIN: &str = "https://api.polar.sh/v1";
const POLAR_SANDBOX_ORIGIN: &str = "https://sandbox-api.polar.sh/v1";

pub const POLAR_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct PolarPage<T> {
    items: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolarProduct {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub is_archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolarCheckout {
    pub id: String,
    pub url: String,
    pub status: Option<String>,
}

#[derive(Clone)]
pub struct PolarClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PolarClient {
    pub fn new(
        access_token: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: if sandbox {
                POLAR_SANDBOX_ORIGIN.to_string()
            } else {
                POLAR_LIVE_ORIGIN.to_string()
            },
            access_token: tok,
            transport,
        })
    }

    pub async fn list_products(&self) -> Result<Vec<PolarProduct>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/products/", self.api_origin))
            .with_bearer_auth(&self.access_token);
        let env: PolarPage<PolarProduct> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.items)
    }

    pub async fn create_checkout(
        &self,
        product_price_id: &str,
        success_url: &str,
    ) -> Result<PolarCheckout, IntegrationError> {
        let pid = require_non_empty(PROVIDER, "product_price_id", product_price_id)?;
        let ok_url = require_non_empty(PROVIDER, "success_url", success_url)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/checkouts/", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "product_price_id": pid, "success_url": ok_url }),
            )?;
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
    async fn lists_products_and_creates_checkout() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "items": [{ "id": "pr1", "name": "License", "is_archived": false }] }),
            ),
            HttpResponse::json_ok(
                json!({ "id": "chk1", "url": "https://polar.sh/checkout/chk1", "status": "open" }),
            ),
        ]));
        let client = PolarClient::new("polar_oat", true, mock).unwrap();
        assert_eq!(client.list_products().await.unwrap()[0].id, "pr1");
        assert_eq!(
            client
                .create_checkout("price1", "https://creator.example/ok")
                .await
                .unwrap()
                .id,
            "chk1"
        );
    }
}
