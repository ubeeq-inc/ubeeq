use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "unsplash";
const UNSPLASH_API_ORIGIN: &str = "https://api.unsplash.com";

pub const UNSPLASH_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnsplashPhoto {
    pub id: String,
    pub description: Option<String>,
    pub alt_description: Option<String>,
    #[serde(default)]
    pub likes: u64,
}

#[derive(Clone)]
pub struct UnsplashClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl UnsplashClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: UNSPLASH_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_user_photos(
        &self,
        username: &str,
        page: u32,
        per_page: u8,
    ) -> Result<Vec<UnsplashPhoto>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/users/{user}/photos?page={}&per_page={}",
                self.api_origin,
                page.max(1),
                per_page.clamp(1, 30)
            ),
        )
        .with_bearer_auth(&self.access_token)
        .with_header("accept-version", "v1");
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_photo(&self, photo_id: &str) -> Result<UnsplashPhoto, IntegrationError> {
        let id = require_non_empty(PROVIDER, "photo_id", photo_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/photos/{id}", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_header("accept-version", "v1");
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
    async fn lists_user_photos() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!([
            { "id": "ph1", "description": "Dusk", "likes": 42 }
        ]))]));
        let client = UnsplashClient::new("uns-tok", mock).unwrap();
        let photos = client
            .list_user_photos("photographer", 1, 10)
            .await
            .unwrap();
        assert_eq!(photos[0].likes, 42);
    }
}
