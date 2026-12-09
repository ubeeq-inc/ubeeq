use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, build_multipart_file_body, parse_retry_after_seconds, require_non_empty,
    validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "pixelfed";

pub const PIXELFED_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::EngagementRead,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PixelfedAccount {
    pub id: String,
    pub username: String,
    pub acct: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PixelfedMedia {
    pub id: String,
    #[serde(rename = "type")]
    pub media_type: String,
    pub url: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PixelfedPost {
    pub id: String,
    pub url: Option<String>,
    pub content: String,
    pub visibility: String,
    #[serde(default)]
    pub sensitive: bool,
    pub spoiler_text: Option<String>,
    #[serde(default)]
    pub favourites_count: u64,
    #[serde(default)]
    pub reblogs_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublishPixelfedPostRequest {
    pub status: String,
    pub media_ids: Vec<String>,
    pub visibility: String,
    pub sensitive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spoiler_text: Option<String>,
}

#[derive(Clone)]
pub struct PixelfedClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PixelfedClient {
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

    pub async fn verify_credentials(&self) -> Result<PixelfedAccount, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/api/v1/accounts/verify_credentials", self.origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn upload_media(
        &self,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
        description: Option<&str>,
    ) -> Result<PixelfedMedia, IntegrationError> {
        require_non_empty(PROVIDER, "filename", filename)?;
        if !content_type.starts_with("image/") && !content_type.starts_with("video/") {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "pixelfed media must be image/* or video/*",
            ));
        }
        if bytes.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "media bytes must not be empty",
            ));
        }
        let boundary = "ubeeq-pixelfed-boundary-9c12";
        let mut extras = Vec::new();
        if let Some(desc) = description.filter(|d| !d.trim().is_empty()) {
            extras.push(("description", desc));
        }
        let body =
            build_multipart_file_body(boundary, "file", filename, content_type, bytes, &extras);
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/v1/media", self.origin))
            .with_bearer_auth(&self.access_token)
            .with_raw_body(format!("multipart/form-data; boundary={boundary}"), body);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    /// Publishes a media-first Pixelfed post (requires at least one media_id; spoiler_text auto-sets sensitive=true).
    pub async fn publish_post(
        &self,
        mut payload: PublishPixelfedPostRequest,
    ) -> Result<PixelfedPost, IntegrationError> {
        if payload.media_ids.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "pixelfed posts require at least one media_id",
            ));
        }
        if !matches!(
            payload.visibility.as_str(),
            "public" | "unlisted" | "private"
        ) {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "visibility must be public, unlisted, or private",
            ));
        }
        if payload
            .spoiler_text
            .as_deref()
            .is_some_and(|cw| !cw.trim().is_empty())
        {
            payload.sensitive = true;
        }
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/v1/statuses", self.origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(PROVIDER, &payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_post(&self, post_id: &str) -> Result<PixelfedPost, IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/api/v1/statuses/{id}", self.origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_account_posts(
        &self,
        account_id: &str,
        max_id: Option<&str>,
        limit: u8,
    ) -> Result<Vec<PixelfedPost>, IntegrationError> {
        let id = require_non_empty(PROVIDER, "account_id", account_id)?;
        let clamped = limit.clamp(1, 40);
        let mut url = format!(
            "{}/api/v1/accounts/{id}/statuses?only_media=true&limit={clamped}",
            self.origin
        );
        if let Some(cursor) = max_id.filter(|m| !m.trim().is_empty()) {
            url.push_str(&format!("&max_id={cursor}"));
        }
        let req = HttpRequest::new(HttpMethod::Get, url).with_bearer_auth(&self.access_token);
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
    async fn enforces_media_first_and_auto_sensitive_cw() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": "p1",
            "url": "https://pixelfed.social/p/creator/1",
            "content": "Photo set",
            "visibility": "public",
            "sensitive": true,
            "spoiler_text": "Artistic nudity"
        }))]));
        let client = PixelfedClient::new("https://pixelfed.social", "tok", mock.clone()).unwrap();

        let empty_err = client
            .publish_post(PublishPixelfedPostRequest {
                status: "No photo".into(),
                media_ids: vec![],
                visibility: "public".into(),
                sensitive: false,
                spoiler_text: None,
            })
            .await
            .unwrap_err();
        assert_eq!(empty_err.kind, IntegrationErrorKind::Validation);

        let post = client
            .publish_post(PublishPixelfedPostRequest {
                status: "Photo set".into(),
                media_ids: vec!["m1".into()],
                visibility: "public".into(),
                sensitive: false,
                spoiler_text: Some("Artistic nudity".into()),
            })
            .await
            .unwrap();
        assert!(post.sensitive);
        let req_body =
            String::from_utf8(mock.recorded_requests()[0].body.clone().unwrap()).unwrap();
        assert!(req_body.contains("\"sensitive\":true"));
    }
}
