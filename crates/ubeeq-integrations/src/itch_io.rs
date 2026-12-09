use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "itch_io";
const ITCH_API_ORIGIN: &str = "https://itch.io/api/1";

pub const ITCH_IO_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct ItchGamesEnvelope {
    games: Vec<ItchGame>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItchGame {
    pub id: u64,
    pub title: String,
    pub url: Option<String>,
    #[serde(default)]
    pub published: bool,
}

#[derive(Clone)]
pub struct ItchIoClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl ItchIoClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: ITCH_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn list_my_games(&self) -> Result<Vec<ItchGame>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/{}/my-games", self.api_origin, self.api_key),
        );
        let env: ItchGamesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.games)
    }

    pub async fn verify_download_key(
        &self,
        game_id: u64,
        download_key: &str,
    ) -> Result<serde_json::Value, IntegrationError> {
        let dk = require_non_empty(PROVIDER, "download_key", download_key)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/{}/game/{game_id}/download_keys?download_key={dk}",
                self.api_origin, self.api_key
            ),
        );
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
    async fn lists_games_and_verifies_download_key() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "games": [{ "id": 42, "title": "Indie Zine", "published": true }] }),
            ),
            HttpResponse::json_ok(json!({ "download_key": { "id": 9, "owner_id": 1 } })),
        ]));
        let client = ItchIoClient::new("itch-key", mock).unwrap();
        assert_eq!(client.list_my_games().await.unwrap()[0].id, 42);
        let dk = client.verify_download_key(42, "dk-abc").await.unwrap();
        assert_eq!(dk["download_key"]["id"], 9);
    }
}
