use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "buzzsprout";
const BUZZSPROUT_API_ORIGIN: &str = "https://www.buzzsprout.com/api";

pub const BUZZSPROUT_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuzzsproutEpisode {
    pub id: u64,
    pub title: String,
    pub audio_url: Option<String>,
    #[serde(default)]
    pub private: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateBuzzsproutEpisodeRequest {
    pub title: String,
    pub audio_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub private: bool,
}

#[derive(Clone)]
pub struct BuzzsproutClient {
    api_origin: String,
    podcast_id: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl BuzzsproutClient {
    pub fn new(
        podcast_id: &str,
        api_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let pid = require_non_empty(PROVIDER, "podcast_id", podcast_id)?;
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: BUZZSPROUT_API_ORIGIN.to_string(),
            podcast_id: pid,
            api_token: tok,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, suffix: &str) -> HttpRequest {
        HttpRequest::new(
            method,
            format!("{}/{}/{suffix}", self.api_origin, self.podcast_id),
        )
        .with_header("authorization", format!("Token token={}", self.api_token))
    }

    pub async fn list_episodes(&self) -> Result<Vec<BuzzsproutEpisode>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "episodes.json");
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_episode(
        &self,
        payload: &CreateBuzzsproutEpisodeRequest,
    ) -> Result<BuzzsproutEpisode, IntegrationError> {
        require_non_empty(PROVIDER, "title", &payload.title)?;
        let req = self
            .authed(HttpMethod::Post, "episodes.json")
            .with_json_body(PROVIDER, payload)?;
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
    async fn creates_and_lists_episodes() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": 10, "title": "Ep 1", "private": true })),
            HttpResponse::json_ok(json!([{ "id": 10, "title": "Ep 1", "private": true }])),
        ]));
        let client = BuzzsproutClient::new("12345", "bz-tok", mock).unwrap();
        let ep = client
            .create_episode(&CreateBuzzsproutEpisodeRequest {
                title: "Ep 1".into(),
                audio_url: "https://cdn.example/ep1.mp3".into(),
                description: None,
                private: true,
            })
            .await
            .unwrap();
        assert_eq!(ep.id, 10);
        assert_eq!(client.list_episodes().await.unwrap().len(), 1);
    }
}
