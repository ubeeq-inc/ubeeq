use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "dailymotion";
const DM_API_ORIGIN: &str = "https://api.dailymotion.com";

pub const DAILYMOTION_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct DmList<T> {
    list: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailymotionVideo {
    pub id: String,
    pub title: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailymotionUploadEndpoint {
    pub upload_url: String,
    pub progress_url: Option<String>,
}

#[derive(Clone)]
pub struct DailymotionClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl DailymotionClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: DM_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_my_videos(
        &self,
        limit: u8,
    ) -> Result<Vec<DailymotionVideo>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/me/videos?fields=id,title,url&limit={}",
                self.api_origin,
                limit.clamp(1, 100)
            ),
        )
        .with_bearer_auth(&self.access_token);
        let env: DmList<DailymotionVideo> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.list)
    }

    pub async fn get_upload_url(&self) -> Result<DailymotionUploadEndpoint, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/file/upload", self.api_origin))
            .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_video(&self, video_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "video_id", video_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/video/{id}", self.api_origin),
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
    async fn lists_videos_and_gets_upload_url() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "list": [{ "id": "x8abc", "title": "Short Film" }] })),
            HttpResponse::json_ok(json!({ "upload_url": "https://upload.dailymotion.com/1" })),
        ]));
        let client = DailymotionClient::new("dm-tok", mock).unwrap();
        assert_eq!(client.list_my_videos(10).await.unwrap()[0].id, "x8abc");
        assert!(
            client
                .get_upload_url()
                .await
                .unwrap()
                .upload_url
                .starts_with("https://")
        );
    }
}
