use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "whop";
const WHOP_API_ORIGIN: &str = "https://api.whop.com/api/v5";

pub const WHOP_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct WhopPage<T> {
    data: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WhopMembership {
    pub id: String,
    pub status: String,
    pub valid: bool,
    pub product_id: Option<String>,
}

#[derive(Clone)]
pub struct WhopClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl WhopClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: WHOP_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn list_memberships(
        &self,
        page: u32,
    ) -> Result<Vec<WhopMembership>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/company/memberships?page={}",
                self.api_origin,
                page.max(1)
            ),
        )
        .with_bearer_auth(&self.api_key);
        let env: WhopPage<WhopMembership> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn validate_license(
        &self,
        membership_id: &str,
        metadata: Option<serde_json::Value>,
    ) -> Result<WhopMembership, IntegrationError> {
        let id = require_non_empty(PROVIDER, "membership_id", membership_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!(
                "{}/company/memberships/{id}/validate_license",
                self.api_origin
            ),
        )
        .with_bearer_auth(&self.api_key)
        .with_json_body(PROVIDER, &serde_json::json!({ "metadata": metadata }))?;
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
    async fn lists_memberships_and_validates_license() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "data": [{ "id": "mem_1", "status": "active", "valid": true }] }),
            ),
            HttpResponse::json_ok(json!({ "id": "mem_1", "status": "active", "valid": true })),
        ]));
        let client = WhopClient::new("whop-key", mock).unwrap();
        assert_eq!(client.list_memberships(1).await.unwrap()[0].id, "mem_1");
        assert!(client.validate_license("mem_1", None).await.unwrap().valid);
    }
}
