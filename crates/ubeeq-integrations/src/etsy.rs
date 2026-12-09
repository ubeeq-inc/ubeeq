use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "etsy";
const ETSY_API_ORIGIN: &str = "https://openapi.etsy.com/v3/application";

pub const ETSY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct EtsyResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EtsyListing {
    pub listing_id: u64,
    pub title: String,
    pub state: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateEtsyDraftListingRequest {
    pub quantity: u32,
    pub title: String,
    pub description: String,
    pub price: f64,
    pub who_made: String,
    pub when_made: String,
    pub taxonomy_id: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EtsyReceipt {
    pub receipt_id: u64,
    pub status: Option<String>,
    #[serde(default)]
    pub is_paid: bool,
    #[serde(default)]
    pub is_shipped: bool,
}

#[derive(Clone)]
pub struct EtsyClient {
    api_origin: String,
    api_key: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl EtsyClient {
    pub fn new(
        api_key: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: ETSY_API_ORIGIN.to_string(),
            api_key: key,
            access_token: token,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("x-api-key", self.api_key.clone())
            .with_bearer_auth(&self.access_token)
    }

    pub async fn list_active_listings(
        &self,
        shop_id: u64,
        limit: u8,
        offset: u32,
    ) -> Result<Vec<EtsyListing>, IntegrationError> {
        let clamped = limit.clamp(1, 100);
        let req = self.authed(
            HttpMethod::Get,
            &format!("shops/{shop_id}/listings/active?limit={clamped}&offset={offset}"),
        );
        let env: EtsyResults<EtsyListing> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn create_draft_listing(
        &self,
        shop_id: u64,
        payload: &CreateEtsyDraftListingRequest,
    ) -> Result<EtsyListing, IntegrationError> {
        require_non_empty(PROVIDER, "title", &payload.title)?;
        let req = self
            .authed(HttpMethod::Post, &format!("shops/{shop_id}/listings"))
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_listing(&self, listing_id: u64) -> Result<(), IntegrationError> {
        let req = self.authed(HttpMethod::Delete, &format!("listings/{listing_id}"));
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn list_receipts(
        &self,
        shop_id: u64,
        limit: u8,
    ) -> Result<Vec<EtsyReceipt>, IntegrationError> {
        let clamped = limit.clamp(1, 100);
        let req = self.authed(
            HttpMethod::Get,
            &format!("shops/{shop_id}/receipts?limit={clamped}"),
        );
        let env: EtsyResults<EtsyReceipt> = self.send_checked(req).await?.parse_json(PROVIDER)?;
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
    async fn lists_listings_and_receipts_with_api_key_and_bearer() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "results": [{ "listing_id": 77, "title": "Enamel Pin", "state": "active", "quantity": 10 }]
            })),
            HttpResponse::json_ok(json!({
                "results": [{ "receipt_id": 900, "status": "Paid", "is_paid": true, "is_shipped": false }]
            })),
        ]));
        let client = EtsyClient::new("etsy-key", "etsy-oauth", mock.clone()).unwrap();
        let listings = client.list_active_listings(1234, 25, 0).await.unwrap();
        assert_eq!(listings[0].listing_id, 77);
        let receipts = client.list_receipts(1234, 10).await.unwrap();
        assert!(receipts[0].is_paid);
        assert_eq!(
            mock.recorded_requests()[0]
                .headers
                .get("x-api-key")
                .map(String::as_str),
            Some("etsy-key")
        );
    }
}
