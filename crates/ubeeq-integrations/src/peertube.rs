use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, build_multipart_file_body, parse_retry_after_seconds, require_non_empty,
    validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "peertube";

pub const PEERTUBE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::EngagementRead,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerTubeUser {
    pub id: u64,
    pub username: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerTubeChannel {
    pub id: u64,
    pub name: String,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerTubeVideo {
    pub id: u64,
    pub uuid: String,
    pub name: String,
    pub url: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub nsfw: bool,
    #[serde(default)]
    pub views: u64,
    #[serde(default)]
    pub likes: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct PeerTubeList<T> {
    pub data: Vec<T>,
}

#[derive(Debug, Clone, Deserialize)]
struct PeerTubeUploadEnvelope {
    pub video: PeerTubeVideoRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerTubeVideoRef {
    pub id: u64,
    pub uuid: String,
    #[serde(rename = "shortUUID")]
    pub short_uuid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UploadPeerTubeVideoRequest<'a> {
    pub channel_id: u64,
    pub name: &'a str,
    pub privacy: u8,
    pub nsfw: bool,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdatePeerTubeVideoRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nsfw: Option<bool>,
}

#[derive(Clone)]
pub struct PeerTubeClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PeerTubeClient {
    pub fn new(
        instance_url: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            origin,
            access_token: token,
            transport,
        })
    }

    pub async fn get_me(&self) -> Result<PeerTubeUser, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/api/v1/users/me", self.origin))
            .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_channel_videos(
        &self,
        channel_handle: &str,
        start: u32,
        count: u8,
    ) -> Result<Vec<PeerTubeVideo>, IntegrationError> {
        let handle = require_non_empty(PROVIDER, "channel_handle", channel_handle)?;
        let clamped = count.clamp(1, 100);
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/api/v1/video-channels/{handle}/videos?start={start}&count={clamped}",
                self.origin
            ),
        )
        .with_bearer_auth(&self.access_token);
        let list: PeerTubeList<PeerTubeVideo> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(list.data)
    }

    pub async fn upload_video(
        &self,
        input: &UploadPeerTubeVideoRequest<'_>,
    ) -> Result<PeerTubeVideoRef, IntegrationError> {
        require_non_empty(PROVIDER, "name", input.name)?;
        require_non_empty(PROVIDER, "filename", input.filename)?;
        if input.bytes.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "video bytes must not be empty",
            ));
        }
        let channel_s = input.channel_id.to_string();
        let privacy_s = input.privacy.to_string();
        let nsfw_s = if input.nsfw { "true" } else { "false" };
        let boundary = "ubeeq-peertube-boundary-4e1a";
        let body = build_multipart_file_body(
            boundary,
            "videofile",
            input.filename,
            input.content_type,
            input.bytes,
            &[
                ("channelId", &channel_s),
                ("name", input.name),
                ("privacy", &privacy_s),
                ("nsfw", nsfw_s),
            ],
        );
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/v1/videos/upload", self.origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_raw_body(format!("multipart/form-data; boundary={boundary}"), body);
        let env: PeerTubeUploadEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.video)
    }

    pub async fn update_video(
        &self,
        video_id_or_uuid: &str,
        payload: &UpdatePeerTubeVideoRequest,
    ) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "video_id_or_uuid", video_id_or_uuid)?;
        let req = HttpRequest::new(
            HttpMethod::Put,
            format!("{}/api/v1/videos/{id}", self.origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn delete_video(&self, video_id_or_uuid: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "video_id_or_uuid", video_id_or_uuid)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/api/v1/videos/{id}", self.origin),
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
    async fn uploads_lists_and_deletes_peertube_video() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "video": { "id": 9, "uuid": "abc-uuid", "shortUUID": "abc" }
            })),
            HttpResponse::json_ok(json!({
                "data": [{ "id": 9, "uuid": "abc-uuid", "name": "Demo", "nsfw": false, "views": 12, "likes": 2 }]
            })),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = PeerTubeClient::new("https://tilvids.com", "pt-token", mock.clone()).unwrap();
        let uploaded = client
            .upload_video(&UploadPeerTubeVideoRequest {
                channel_id: 1,
                name: "Demo",
                privacy: 1,
                nsfw: false,
                filename: "demo.mp4",
                content_type: "video/mp4",
                bytes: b"mp4bytes",
            })
            .await
            .unwrap();
        assert_eq!(uploaded.uuid, "abc-uuid");

        let list = client
            .list_channel_videos("my_channel", 0, 10)
            .await
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].views, 12);

        client.delete_video("abc-uuid").await.unwrap();
        assert_eq!(mock.recorded_requests().len(), 3);
    }
}
