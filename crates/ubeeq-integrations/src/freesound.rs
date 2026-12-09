use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "freesound";
const FREESOUND_API_ORIGIN: &str = "https://freesound.org/apiv2";

pub const FREESOUND_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct FreesoundResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreesoundSound {
    pub id: u64,
    pub name: String,
    pub license: Option<String>,
    pub username: Option<String>,
}

#[derive(Clone)]
pub struct FreesoundClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl FreesoundClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: FREESOUND_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_user_sounds(
        &self,
        username: &str,
    ) -> Result<Vec<FreesoundSound>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/users/{user}/sounds/", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        let env: FreesoundResults<FreesoundSound> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn get_sound(&self, sound_id: u64) -> Result<FreesoundSound, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/sounds/{sound_id}/", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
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
    async fn lists_user_sounds() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "results": [{ "id": 44, "name": "Rain Loop", "license": "CC0" }]
        }))]));
        let client = FreesoundClient::new("fs-tok", mock).unwrap();
        assert_eq!(client.list_user_sounds("foley").await.unwrap()[0].id, 44);
    }
}
