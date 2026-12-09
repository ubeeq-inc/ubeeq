use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "castopod";

pub const CASTOPOD_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CastopodActor {
    pub id: String,
    pub preferred_username: Option<String>,
    pub name: Option<String>,
    pub outbox: Option<String>,
}

/// Self-hosted federated podcast client (ActivityPub Actor/Outbox + Podcasting 2.0 RSS).
#[derive(Clone)]
pub struct CastopodClient {
    origin: String,
    transport: Arc<dyn HttpTransport>,
}

impl CastopodClient {
    pub fn new(
        instance_url: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        Ok(Self { origin, transport })
    }

    pub async fn get_podcast_actor(
        &self,
        podcast_handle: &str,
    ) -> Result<CastopodActor, IntegrationError> {
        let handle = require_non_empty(PROVIDER, "podcast_handle", podcast_handle)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/@{handle}", self.origin))
            .with_header("accept", "application/activity+json");
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn fetch_rss_feed(&self, podcast_handle: &str) -> Result<String, IntegrationError> {
        let handle = require_non_empty(PROVIDER, "podcast_handle", podcast_handle)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/@{handle}/feed.xml", self.origin),
        )
        .with_header("accept", "application/rss+xml");
        Ok(self.send_checked(req).await?.text())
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
    async fn fetches_activitypub_actor_and_rss() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "id": "https://pod.example/@show",
                "preferred_username": "show",
                "name": "My Show",
                "outbox": "https://pod.example/@show/outbox"
            })),
            HttpResponse {
                status: 200,
                headers: Default::default(),
                body: b"<rss></rss>".to_vec(),
            },
        ]));
        let client = CastopodClient::new("https://pod.example", mock).unwrap();
        let actor = client.get_podcast_actor("show").await.unwrap();
        assert_eq!(actor.id, "https://pod.example/@show");
        assert!(
            client
                .fetch_rss_feed("show")
                .await
                .unwrap()
                .contains("<rss>")
        );
    }
}
