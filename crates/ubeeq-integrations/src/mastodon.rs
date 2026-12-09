use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, build_multipart_file_body, parse_retry_after_seconds, require_non_empty,
    validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mastodon";

pub const MASTODON_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct MastodonAccount {
    pub id: String,
    pub username: String,
    pub acct: String,
    pub url: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MastodonMediaAttachment {
    pub id: String,
    #[serde(rename = "type")]
    pub media_type: String,
    pub url: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MastodonStatus {
    pub id: String,
    pub url: Option<String>,
    pub uri: Option<String>,
    pub content: String,
    pub visibility: String,
    #[serde(default)]
    pub sensitive: bool,
    pub spoiler_text: Option<String>,
    #[serde(default)]
    pub favourites_count: u64,
    #[serde(default)]
    pub reblogs_count: u64,
    #[serde(default)]
    pub replies_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublishMastodonStatusRequest {
    pub status: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spoiler_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

#[derive(Clone)]
pub struct MastodonClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl MastodonClient {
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

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub async fn verify_credentials(&self) -> Result<MastodonAccount, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/api/v1/accounts/verify_credentials", self.origin),
        )
        .with_bearer_auth(&self.access_token);
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn upload_media(
        &self,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
        description: Option<&str>,
    ) -> Result<MastodonMediaAttachment, IntegrationError> {
        require_non_empty(PROVIDER, "filename", filename)?;
        require_non_empty(PROVIDER, "content_type", content_type)?;
        if bytes.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "media bytes must not be empty",
            ));
        }
        let boundary = "ubeeq-mastodon-boundary-7f9a";
        let mut extras = Vec::new();
        if let Some(desc) = description.filter(|d| !d.trim().is_empty()) {
            extras.push(("description", desc));
        }
        let body =
            build_multipart_file_body(boundary, "file", filename, content_type, bytes, &extras);
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/v2/media", self.origin))
            .with_bearer_auth(&self.access_token)
            .with_raw_body(format!("multipart/form-data; boundary={boundary}"), body);
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn publish_status(
        &self,
        payload: &PublishMastodonStatusRequest,
        idempotency_key: Option<&str>,
    ) -> Result<MastodonStatus, IntegrationError> {
        if payload.status.trim().is_empty() && payload.media_ids.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "status text or at least one media_id is required",
            ));
        }
        let mut req =
            HttpRequest::new(HttpMethod::Post, format!("{}/api/v1/statuses", self.origin))
                .with_bearer_auth(&self.access_token)
                .with_json_body(PROVIDER, payload)?;
        if let Some(key) = idempotency_key.filter(|k| !k.trim().is_empty()) {
            req = req.with_header("idempotency-key", key);
        }
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn update_status(
        &self,
        status_id: &str,
        payload: &PublishMastodonStatusRequest,
    ) -> Result<MastodonStatus, IntegrationError> {
        let id = require_non_empty(PROVIDER, "status_id", status_id)?;
        let req = HttpRequest::new(
            HttpMethod::Put,
            format!("{}/api/v1/statuses/{id}", self.origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, payload)?;
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn delete_status(&self, status_id: &str) -> Result<MastodonStatus, IntegrationError> {
        let id = require_non_empty(PROVIDER, "status_id", status_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/api/v1/statuses/{id}", self.origin),
        )
        .with_bearer_auth(&self.access_token);
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn get_status(&self, status_id: &str) -> Result<MastodonStatus, IntegrationError> {
        let id = require_non_empty(PROVIDER, "status_id", status_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/api/v1/statuses/{id}", self.origin),
        )
        .with_bearer_auth(&self.access_token);
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
    }

    pub async fn list_account_statuses(
        &self,
        account_id: &str,
        max_id: Option<&str>,
        limit: u8,
    ) -> Result<Vec<MastodonStatus>, IntegrationError> {
        let id = require_non_empty(PROVIDER, "account_id", account_id)?;
        let clamped = limit.clamp(1, 40);
        let mut url = format!(
            "{}/api/v1/accounts/{id}/statuses?limit={clamped}",
            self.origin
        );
        if let Some(cursor) = max_id.filter(|m| !m.trim().is_empty()) {
            url.push_str(&format!("&max_id={cursor}"));
        }
        let req = HttpRequest::new(HttpMethod::Get, url).with_bearer_auth(&self.access_token);
        let resp = self.send_checked(req).await?;
        resp.parse_json(PROVIDER)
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

    #[test]
    fn rejects_private_and_http_instance_urls() {
        let mock = Arc::new(MockTransport::default());
        assert!(MastodonClient::new("http://mastodon.social", "tok", mock.clone()).is_err());
        assert!(MastodonClient::new("https://127.0.0.1", "tok", mock.clone()).is_err());
        assert!(MastodonClient::new("https://10.0.0.5", "tok", mock.clone()).is_err());
        assert!(MastodonClient::new("https://mastodon.art/subpath", "tok", mock).is_err());
    }

    #[tokio::test]
    async fn verify_publish_and_delete_status() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "id": "42",
                "username": "creator",
                "acct": "creator",
                "url": "https://mastodon.art/@creator"
            })),
            HttpResponse::json_ok(json!({
                "id": "1001",
                "url": "https://mastodon.art/@creator/1001",
                "content": "<p>Hello world</p>",
                "visibility": "public",
                "sensitive": false,
                "favourites_count": 3,
                "reblogs_count": 1,
                "replies_count": 0
            })),
            HttpResponse::json_ok(json!({
                "id": "1001",
                "content": "<p>Hello world</p>",
                "visibility": "public"
            })),
        ]));

        let client = MastodonClient::new("https://mastodon.art", "secret-token", mock.clone())
            .expect("client");
        let acct = client.verify_credentials().await.expect("verify");
        assert_eq!(acct.id, "42");

        let created = client
            .publish_status(
                &PublishMastodonStatusRequest {
                    status: "Hello world".into(),
                    media_ids: vec![],
                    visibility: Some("public".into()),
                    sensitive: None,
                    spoiler_text: None,
                    in_reply_to_id: None,
                    language: Some("en".into()),
                },
                Some("idem-1"),
            )
            .await
            .expect("publish");
        assert_eq!(created.id, "1001");
        assert_eq!(created.favourites_count, 3);

        let deleted = client.delete_status("1001").await.expect("delete");
        assert_eq!(deleted.id, "1001");

        let reqs = mock.recorded_requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(
            reqs[1].headers.get("idempotency-key").map(String::as_str),
            Some("idem-1")
        );
    }
}
