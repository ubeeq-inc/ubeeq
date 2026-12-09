use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "shootproof";
const SHOOTPROOF_API_ORIGIN: &str = "https://api.shootproof.com/studio";

pub const SHOOTPROOF_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::SourceMigration,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct ShootProofItems<T> {
    items: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShootProofEvent {
    pub id: u64,
    pub name: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShootProofPhoto {
    pub id: u64,
    pub name: String,
    pub original_url: Option<String>,
}

#[derive(Clone)]
pub struct ShootProofClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ShootProofClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: SHOOTPROOF_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_events(
        &self,
        brand_id: u64,
    ) -> Result<Vec<ShootProofEvent>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/brand/{brand_id}/event", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        let env: ShootProofItems<ShootProofEvent> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.items)
    }

    pub async fn list_event_photos(
        &self,
        brand_id: u64,
        event_id: u64,
    ) -> Result<Vec<ShootProofPhoto>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/brand/{brand_id}/event/{event_id}/photo",
                self.api_origin
            ),
        )
        .with_bearer_auth(&self.access_token);
        let env: ShootProofItems<ShootProofPhoto> =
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
    async fn lists_galleries_and_photos_for_migration() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "items": [{ "id": 11, "name": "Wedding 2026", "status": "active" }] }),
            ),
            HttpResponse::json_ok(json!({ "items": [{ "id": 22, "name": "IMG_001.jpg" }] })),
        ]));
        let client = ShootProofClient::new("sp-tok", mock).unwrap();
        let events = client.list_events(1).await.unwrap();
        assert_eq!(events[0].id, 11);
        let photos = client.list_event_photos(1, 11).await.unwrap();
        assert_eq!(photos[0].id, 22);
    }
}
