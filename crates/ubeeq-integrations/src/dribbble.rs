use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "dribbble";
const DRIBBBLE_API_ORIGIN: &str = "https://api.dribbble.com/v2";

pub const DRIBBBLE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DribbbleShot {
    pub id: u64,
    pub title: String,
    pub html_url: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone)]
pub struct DribbbleClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl DribbbleClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: DRIBBBLE_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_shots(
        &self,
        page: u32,
        per_page: u8,
    ) -> Result<Vec<DribbbleShot>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/user/shots?page={}&per_page={}",
                self.api_origin,
                page.max(1),
                per_page.clamp(1, 100)
            ),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_shot(&self, shot_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/shots/{shot_id}", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?;
        Ok(())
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
    async fn lists_and_deletes_shots() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!([{ "id": 501, "title": "UI Kit", "html_url": "https://dribbble.com/shots/501" }]),
            ),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = DribbbleClient::new("drb-tok", mock).unwrap();
        assert_eq!(client.list_shots(1, 20).await.unwrap()[0].id, 501);
        client.delete_shot(501).await.unwrap();
    }
}
