use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "big_cartel";
const BIG_CARTEL_API_ORIGIN: &str = "https://api.bigcartel.com/v1";

pub const BIG_CARTEL_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct BcList<T> {
    data: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BigCartelResource {
    pub id: String,
    #[serde(rename = "type")]
    pub resource_type: String,
    pub attributes: serde_json::Value,
}

#[derive(Clone)]
pub struct BigCartelClient {
    api_origin: String,
    account_id: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl BigCartelClient {
    pub fn new(
        account_id: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let acct = require_non_empty(PROVIDER, "account_id", account_id)?;
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: BIG_CARTEL_API_ORIGIN.to_string(),
            account_id: acct,
            access_token: tok,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, suffix: &str) -> HttpRequest {
        HttpRequest::new(
            method,
            format!("{}/accounts/{}/{suffix}", self.api_origin, self.account_id),
        )
        .with_bearer_auth(&self.access_token)
        .with_header("accept", "application/vnd.api+json")
    }

    pub async fn list_products(&self) -> Result<Vec<BigCartelResource>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "products");
        let env: BcList<BigCartelResource> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn list_orders(&self) -> Result<Vec<BigCartelResource>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "orders");
        let env: BcList<BigCartelResource> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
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
    async fn lists_store_products() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": [{ "id": "p1", "type": "products", "attributes": { "name": "Screenprint" } }]
        }))]));
        let client = BigCartelClient::new("acct1", "bc-tok", mock).unwrap();
        assert_eq!(client.list_products().await.unwrap()[0].id, "p1");
    }
}
