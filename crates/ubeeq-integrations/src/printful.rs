use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "printful";
const PRINTFUL_API_ORIGIN: &str = "https://api.printful.com";

pub const PRINTFUL_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Deserialize)]
struct PrintfulEnvelope<T> {
    result: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrintfulSyncProduct {
    pub id: u64,
    pub external_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub variants: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrintfulOrderRecipient {
    pub name: String,
    pub address1: String,
    pub city: String,
    pub country_code: String,
    pub zip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrintfulOrderItem {
    pub sync_variant_id: u64,
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatePrintfulOrderRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    pub recipient: PrintfulOrderRecipient,
    pub items: Vec<PrintfulOrderItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrintfulOrder {
    pub id: u64,
    pub external_id: Option<String>,
    pub status: String,
}

#[derive(Clone)]
pub struct PrintfulClient {
    api_origin: String,
    access_token: String,
    store_id: Option<String>,
    transport: Arc<dyn HttpTransport>,
}

impl PrintfulClient {
    pub fn new(
        access_token: &str,
        store_id: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: PRINTFUL_API_ORIGIN.to_string(),
            access_token: token,
            store_id: store_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        let mut req = HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_bearer_auth(&self.access_token);
        if let Some(sid) = &self.store_id {
            req = req.with_header("x-pf-store-id", sid.clone());
        }
        req
    }

    pub async fn list_sync_products(&self) -> Result<Vec<PrintfulSyncProduct>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "store/products");
        let env: PrintfulEnvelope<Vec<PrintfulSyncProduct>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.result)
    }

    pub async fn create_order(
        &self,
        payload: &CreatePrintfulOrderRequest,
        confirm: bool,
    ) -> Result<PrintfulOrder, IntegrationError> {
        let path = if confirm {
            "orders?confirm=true"
        } else {
            "orders"
        };
        let req = self
            .authed(HttpMethod::Post, path)
            .with_json_body(PROVIDER, payload)?;
        let env: PrintfulEnvelope<PrintfulOrder> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.result)
    }

    pub async fn get_order(&self, order_id: u64) -> Result<PrintfulOrder, IntegrationError> {
        let req = self.authed(HttpMethod::Get, &format!("orders/{order_id}"));
        let env: PrintfulEnvelope<PrintfulOrder> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.result)
    }

    pub async fn cancel_order(&self, order_id: u64) -> Result<PrintfulOrder, IntegrationError> {
        let req = self.authed(HttpMethod::Delete, &format!("orders/{order_id}"));
        let env: PrintfulEnvelope<PrintfulOrder> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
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
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn lists_products_and_creates_order() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "result": [{ "id": 10, "external_id": "work-1", "name": "Art Print", "variants": 3 }]
            })),
            HttpResponse::json_ok(json!({
                "result": { "id": 500, "external_id": "ord-1", "status": "draft" }
            })),
        ]));
        let client = PrintfulClient::new("pf-token", Some("store-9"), mock.clone()).unwrap();
        let prods = client.list_sync_products().await.unwrap();
        assert_eq!(prods[0].name, "Art Print");
        let ord = client
            .create_order(
                &CreatePrintfulOrderRequest {
                    external_id: Some("ord-1".into()),
                    recipient: PrintfulOrderRecipient {
                        name: "A. Buyer".into(),
                        address1: "123 Main".into(),
                        city: "Austin".into(),
                        country_code: "US".into(),
                        zip: "78701".into(),
                        state_code: Some("TX".into()),
                    },
                    items: vec![PrintfulOrderItem {
                        sync_variant_id: 99,
                        quantity: 1,
                    }],
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(ord.id, 500);
        assert_eq!(
            mock.recorded_requests()[0]
                .headers
                .get("x-pf-store-id")
                .map(String::as_str),
            Some("store-9")
        );
    }
}
