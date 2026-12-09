use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "funkwhale";

pub const FUNKWHALE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct FunkwhaleResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FunkwhaleTrack {
    pub id: u64,
    pub title: String,
    pub fid: Option<String>,
}

#[derive(Clone)]
pub struct FunkwhaleClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl FunkwhaleClient {
    pub fn new(
        instance_url: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            origin,
            access_token: tok,
            transport,
        })
    }

    pub async fn list_tracks(&self, page: u32) -> Result<Vec<FunkwhaleTrack>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/api/v1/tracks?page={}", self.origin, page.max(1)),
        )
        .with_bearer_auth(&self.access_token);
        let env: FunkwhaleResults<FunkwhaleTrack> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn delete_upload(&self, upload_uuid: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "upload_uuid", upload_uuid)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/api/v1/uploads/{id}/", self.origin),
        )
        .with_bearer_auth(&self.access_token);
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
    async fn lists_tracks_on_federated_instance() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "results": [{ "id": 5, "title": "Ambient Tape", "fid": "https://audio.example/tracks/5" }]
        }))]));
        let client = FunkwhaleClient::new("https://audio.example", "fw-tok", mock).unwrap();
        assert_eq!(client.list_tracks(1).await.unwrap()[0].id, 5);
    }
}
