use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mirlo";
const DEFAULT_MIRLO_ORIGIN: &str = "https://api.mirlo.space";

pub const MIRLO_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct MirloResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MirloTrackGroup {
    pub id: u64,
    pub title: String,
    pub slug: Option<String>,
    pub published: Option<bool>,
}

#[derive(Clone)]
pub struct MirloClient {
    origin: String,
    transport: Arc<dyn HttpTransport>,
}

impl MirloClient {
    pub fn new(
        instance_url: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = match instance_url.filter(|s| !s.trim().is_empty()) {
            Some(url) => validate_public_https_origin(PROVIDER, url)?,
            None => DEFAULT_MIRLO_ORIGIN.to_string(),
        };
        Ok(Self { origin, transport })
    }

    pub async fn list_artist_track_groups(
        &self,
        artist_slug: &str,
    ) -> Result<Vec<MirloTrackGroup>, IntegrationError> {
        let slug = require_non_empty(PROVIDER, "artist_slug", artist_slug)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/v1/artists/{slug}/trackGroups", self.origin),
        );
        let env: MirloResults<MirloTrackGroup> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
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
    async fn lists_artist_track_groups() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "results": [{ "id": 12, "title": "EP One", "slug": "ep-one", "published": true }]
        }))]));
        let client = MirloClient::new(None, mock).unwrap();
        let groups = client.list_artist_track_groups("indie-band").await.unwrap();
        assert_eq!(groups[0].title, "EP One");
    }
}
