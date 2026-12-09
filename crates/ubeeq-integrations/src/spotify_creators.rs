use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "spotify_creators";
const SPOTIFY_API_ORIGIN: &str = "https://api.spotify.com/v1";

pub const SPOTIFY_CREATORS_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::EngagementRead,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct SpotifyItems<T> {
    items: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpotifyShow {
    pub id: String,
    pub name: String,
    pub publisher: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpotifyEpisode {
    pub id: String,
    pub name: String,
    pub release_date: Option<String>,
    #[serde(default)]
    pub explicit: bool,
}

#[derive(Clone)]
pub struct SpotifyCreatorsClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl SpotifyCreatorsClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: SPOTIFY_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn get_show(&self, show_id: &str) -> Result<SpotifyShow, IntegrationError> {
        let id = require_non_empty(PROVIDER, "show_id", show_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/shows/{id}", self.api_origin))
            .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_show_episodes(
        &self,
        show_id: &str,
        limit: u8,
        offset: u32,
    ) -> Result<Vec<SpotifyEpisode>, IntegrationError> {
        let id = require_non_empty(PROVIDER, "show_id", show_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/shows/{id}/episodes?limit={}&offset={offset}",
                self.api_origin,
                limit.clamp(1, 50)
            ),
        )
        .with_bearer_auth(&self.access_token);
        let env: SpotifyItems<SpotifyEpisode> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.items)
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
    async fn fetches_show_and_episodes() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "id": "sh1", "name": "Studio Talk", "publisher": "Creator" }),
            ),
            HttpResponse::json_ok(
                json!({ "items": [{ "id": "ep1", "name": "Intro", "explicit": false }] }),
            ),
        ]));
        let client = SpotifyCreatorsClient::new("sp-tok", mock).unwrap();
        assert_eq!(client.get_show("sh1").await.unwrap().name, "Studio Talk");
        assert_eq!(
            client.list_show_episodes("sh1", 10, 0).await.unwrap()[0].id,
            "ep1"
        );
    }
}
