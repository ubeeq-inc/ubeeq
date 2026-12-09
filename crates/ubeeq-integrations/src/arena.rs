use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "arena";
const ARENA_API_ORIGIN: &str = "https://api.are.na/v2";

pub const ARENA_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct ArenaChannel {
    pub id: u64,
    pub slug: String,
    pub title: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArenaBlock {
    pub id: u64,
    pub title: Option<String>,
    pub class: Option<String>,
}

#[derive(Clone)]
pub struct ArenaClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ArenaClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: ARENA_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn get_channel(&self, slug: &str) -> Result<ArenaChannel, IntegrationError> {
        let s = require_non_empty(PROVIDER, "slug", slug)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/channels/{s}", self.api_origin))
            .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_block(
        &self,
        channel_slug: &str,
        source_or_content: &str,
        is_source_url: bool,
    ) -> Result<ArenaBlock, IntegrationError> {
        let slug = require_non_empty(PROVIDER, "channel_slug", channel_slug)?;
        let val = require_non_empty(PROVIDER, "source_or_content", source_or_content)?;
        let payload = if is_source_url {
            serde_json::json!({ "source": val })
        } else {
            serde_json::json!({ "content": val })
        };
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/channels/{slug}/blocks", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, &payload)?;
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
    async fn reads_channel_and_creates_block() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "id": 10, "slug": "moodboard", "title": "Moodboard", "status": "public" }),
            ),
            HttpResponse::json_ok(json!({ "id": 20, "title": "Sketch", "class": "Image" })),
        ]));
        let client = ArenaClient::new("ar-tok", mock).unwrap();
        assert_eq!(client.get_channel("moodboard").await.unwrap().id, 10);
        let blk = client
            .create_block("moodboard", "https://cdn.example/sketch.png", true)
            .await
            .unwrap();
        assert_eq!(blk.id, 20);
    }
}
