use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "wistia";
const WISTIA_API_ORIGIN: &str = "https://api.wistia.com/v1";

pub const WISTIA_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WistiaMedia {
    pub id: u64,
    pub hashed_id: String,
    pub name: String,
    pub status: Option<String>,
}

#[derive(Clone)]
pub struct WistiaClient {
    api_origin: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl WistiaClient {
    pub fn new(
        api_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: WISTIA_API_ORIGIN.to_string(),
            api_token: tok,
            transport,
        })
    }

    pub async fn list_medias(
        &self,
        page: u32,
        per_page: u8,
    ) -> Result<Vec<WistiaMedia>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/medias.json?page={}&per_page={}",
                self.api_origin,
                page.max(1),
                per_page.clamp(1, 100)
            ),
        )
        .with_bearer_auth(&self.api_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_media(&self, hashed_id: &str) -> Result<WistiaMedia, IntegrationError> {
        let id = require_non_empty(PROVIDER, "hashed_id", hashed_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/medias/{id}.json", self.api_origin),
        )
        .with_bearer_auth(&self.api_token);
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
    async fn lists_and_deletes_medias() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!([{ "id": 1, "hashed_id": "abc123", "name": "Course 1", "status": "ready" }]),
            ),
            HttpResponse::json_ok(
                json!({ "id": 1, "hashed_id": "abc123", "name": "Course 1", "status": "ready" }),
            ),
        ]));
        let client = WistiaClient::new("wis-tok", mock).unwrap();
        assert_eq!(
            client.list_medias(1, 10).await.unwrap()[0].hashed_id,
            "abc123"
        );
        assert_eq!(client.delete_media("abc123").await.unwrap().id, 1);
    }
}
