use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "podbean";
const PODBEAN_API_ORIGIN: &str = "https://api.podbean.com/v1";

pub const PODBEAN_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct PodbeanEpisodesEnvelope {
    episodes: Vec<PodbeanEpisode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PodbeanEpisode {
    pub id: String,
    pub title: String,
    pub status: Option<String>,
    pub permalink_url: Option<String>,
}

#[derive(Clone)]
pub struct PodbeanClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PodbeanClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: PODBEAN_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_episodes(
        &self,
        offset: u32,
        limit: u8,
    ) -> Result<Vec<PodbeanEpisode>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/episodes?access_token={}&offset={offset}&limit={}",
                self.api_origin,
                self.access_token,
                limit.clamp(1, 100)
            ),
        );
        let env: PodbeanEpisodesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.episodes)
    }

    pub async fn delete_episode(&self, episode_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "episode_id", episode_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/episodes/{id}/delete", self.api_origin),
        )
        .with_form_body(&[("access_token", self.access_token.clone())]);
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
    async fn lists_and_deletes_episodes() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "episodes": [{ "id": "ep1", "title": "Pilot", "status": "publish" }] }),
            ),
            HttpResponse::json_ok(json!({ "result": "ok" })),
        ]));
        let client = PodbeanClient::new("pb-tok", mock).unwrap();
        assert_eq!(client.list_episodes(0, 10).await.unwrap()[0].id, "ep1");
        client.delete_episode("ep1").await.unwrap();
    }
}
