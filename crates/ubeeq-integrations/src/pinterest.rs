use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "pinterest";
const PINTEREST_API_ORIGIN: &str = "https://api.pinterest.com/v5";

pub const PINTEREST_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Deserialize)]
struct PinterestItems<T> {
    items: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinterestBoard {
    pub id: String,
    pub name: String,
    pub privacy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinterestPin {
    pub id: String,
    pub board_id: Option<String>,
    pub title: Option<String>,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatePinterestPinRequest {
    pub board_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    pub media_source: serde_json::Value,
}

#[derive(Clone)]
pub struct PinterestClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PinterestClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: PINTEREST_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_boards(&self) -> Result<Vec<PinterestBoard>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/boards", self.api_origin))
            .with_bearer_auth(&self.access_token);
        let env: PinterestItems<PinterestBoard> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.items)
    }

    pub async fn create_pin(
        &self,
        payload: &CreatePinterestPinRequest,
    ) -> Result<PinterestPin, IntegrationError> {
        require_non_empty(PROVIDER, "board_id", &payload.board_id)?;
        require_non_empty(PROVIDER, "title", &payload.title)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/pins", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_pin(&self, pin_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "pin_id", pin_id)?;
        let req = HttpRequest::new(HttpMethod::Delete, format!("{}/pins/{id}", self.api_origin))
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
    async fn lists_boards_creates_and_deletes_pin() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "items": [{ "id": "b1", "name": "Portfolio", "privacy": "PUBLIC" }] }),
            ),
            HttpResponse::json_ok(json!({ "id": "pin1", "board_id": "b1", "title": "Print" })),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = PinterestClient::new("pin-tok", mock).unwrap();
        assert_eq!(client.list_boards().await.unwrap()[0].id, "b1");
        let pin = client
            .create_pin(&CreatePinterestPinRequest {
                board_id: "b1".into(),
                title: "Print".into(),
                description: None,
                link: Some("https://creator.example/work/1".into()),
                media_source: json!({ "source_type": "image_url", "url": "https://cdn.example/1.jpg" }),
            })
            .await
            .unwrap();
        assert_eq!(pin.id, "pin1");
        client.delete_pin("pin1").await.unwrap();
    }
}
