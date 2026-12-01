use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "figma_community";
const FIGMA_API_ORIGIN: &str = "https://api.figma.com/v1";

pub const FIGMA_COMMUNITY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FigmaUser {
    pub id: String,
    pub handle: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FigmaFileMeta {
    pub name: String,
    #[serde(rename = "lastModified")]
    pub last_modified: Option<String>,
    pub version: Option<String>,
}

#[derive(Clone)]
pub struct FigmaClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl FigmaClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: FIGMA_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn get_me(&self) -> Result<FigmaUser, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/me", self.api_origin))
            .with_header("x-figma-token", self.access_token.clone());
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_file_meta(&self, file_key: &str) -> Result<FigmaFileMeta, IntegrationError> {
        let key = require_non_empty(PROVIDER, "file_key", file_key)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/files/{key}?depth=1", self.api_origin),
        )
        .with_header("x-figma-token", self.access_token.clone());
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
    async fn fetches_user_and_file_metadata() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": "u1", "handle": "designer" })),
            HttpResponse::json_ok(json!({ "name": "Design System", "version": "123" })),
        ]));
        let client = FigmaClient::new("figd_tok", mock).unwrap();
        assert_eq!(client.get_me().await.unwrap().handle, "designer");
        assert_eq!(
            client.get_file_meta("abcKey").await.unwrap().name,
            "Design System"
        );
    }
}
