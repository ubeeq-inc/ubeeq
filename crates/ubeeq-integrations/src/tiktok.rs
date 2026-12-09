use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "tiktok";
const TIKTOK_API_ORIGIN: &str = "https://open.tiktokapis.com/v2";

pub const TIKTOK_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct TikTokEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TikTokPublishInit {
    pub publish_id: String,
    pub upload_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TikTokPublishStatus {
    pub status: String,
    pub fail_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InitTikTokVideoPublishRequest {
    pub post_info: serde_json::Value,
    pub source_info: serde_json::Value,
}

#[derive(Clone)]
pub struct TikTokClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl TikTokClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: TIKTOK_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn init_video_publish(
        &self,
        payload: &InitTikTokVideoPublishRequest,
    ) -> Result<TikTokPublishInit, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/post/publish/video/init/", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, payload)?;
        let env: TikTokEnvelope<TikTokPublishInit> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn get_publish_status(
        &self,
        publish_id: &str,
    ) -> Result<TikTokPublishStatus, IntegrationError> {
        let id = require_non_empty(PROVIDER, "publish_id", publish_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/post/publish/status/fetch/", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, &serde_json::json!({ "publish_id": id }))?;
        let env: TikTokEnvelope<TikTokPublishStatus> =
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
    async fn initializes_and_polls_video_publish() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "data": { "publish_id": "v_1", "upload_url": "https://upload.tiktok.example/1" } }),
            ),
            HttpResponse::json_ok(
                json!({ "data": { "status": "PUBLISH_COMPLETE", "fail_reason": null } }),
            ),
        ]));
        let client = TikTokClient::new("tt-tok", mock).unwrap();
        let init = client
            .init_video_publish(&InitTikTokVideoPublishRequest {
                post_info: json!({ "title": "Timelapse", "privacy_level": "PUBLIC_TO_EVERYONE" }),
                source_info: json!({ "source": "PULL_FROM_URL", "video_url": "https://cdn.example/v.mp4" }),
            })
            .await
            .unwrap();
        assert_eq!(init.publish_id, "v_1");
        let st = client.get_publish_status("v_1").await.unwrap();
        assert_eq!(st.status, "PUBLISH_COMPLETE");
    }
}
