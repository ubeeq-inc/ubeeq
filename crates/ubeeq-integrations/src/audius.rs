use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "audius";
const DEFAULT_AUDIUS_DISCOVERY: &str = "https://discoveryprovider.audius.co";

pub const AUDIUS_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct AudiusEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudiusTrack {
    pub id: String,
    pub title: String,
    pub permalink: Option<String>,
    #[serde(default)]
    pub play_count: u64,
}

#[derive(Clone)]
pub struct AudiusClient {
    origin: String,
    app_name: String,
    transport: Arc<dyn HttpTransport>,
}

impl AudiusClient {
    pub fn new(
        app_name: &str,
        discovery_node_url: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let app = require_non_empty(PROVIDER, "app_name", app_name)?;
        let origin = match discovery_node_url.filter(|s| !s.trim().is_empty()) {
            Some(url) => validate_public_https_origin(PROVIDER, url)?,
            None => DEFAULT_AUDIUS_DISCOVERY.to_string(),
        };
        Ok(Self {
            origin,
            app_name: app,
            transport,
        })
    }

    pub async fn list_user_tracks(
        &self,
        user_id: &str,
    ) -> Result<Vec<AudiusTrack>, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "user_id", user_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/v1/users/{uid}/tracks?app_name={}",
                self.origin, self.app_name
            ),
        );
        let env: AudiusEnvelope<Vec<AudiusTrack>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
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
    async fn lists_user_tracks() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": [{ "id": "trk1", "title": "Synthwave", "play_count": 900 }]
        }))]));
        let client = AudiusClient::new("ubeeq", None, mock).unwrap();
        let tracks = client.list_user_tracks("u1").await.unwrap();
        assert_eq!(tracks[0].play_count, 900);
    }
}
