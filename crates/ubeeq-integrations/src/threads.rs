use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "threads";
const THREADS_API_ORIGIN: &str = "https://graph.threads.net/v1.0";

pub const THREADS_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::EngagementRead,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadsProfile {
    pub id: String,
    pub username: Option<String>,
    pub name: Option<String>,
    pub threads_profile_picture_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadsIdResponse {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadsPost {
    pub id: String,
    pub text: Option<String>,
    pub media_type: Option<String>,
    pub permalink: Option<String>,
    pub timestamp: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ThreadsDataList<T> {
    data: Vec<T>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadsMediaType {
    Text,
    Image,
    Video,
}

impl ThreadsMediaType {
    fn as_str(&self) -> &'static str {
        match self {
            ThreadsMediaType::Text => "TEXT",
            ThreadsMediaType::Image => "IMAGE",
            ThreadsMediaType::Video => "VIDEO",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateThreadsContainerRequest {
    pub media_type: ThreadsMediaType,
    pub text: Option<String>,
    pub image_url: Option<String>,
    pub video_url: Option<String>,
    pub reply_to_id: Option<String>,
}

/// Verifies Meta Threads `X-Hub-Signature-256` (`sha256=<hex>`) in constant time.
pub fn verify_threads_webhook_signature(
    app_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "app_secret", app_secret)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::WebhookVerification,
                Some(401),
                "missing sha256= prefix in X-Hub-Signature-256",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Hub-Signature-256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct ThreadsClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ThreadsClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: THREADS_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn get_profile(&self) -> Result<ThreadsProfile, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/me?fields=id,username,name,threads_profile_picture_url",
                self.api_origin
            ),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    /// Step 1 of the Threads two-step publish flow: create a media container.
    pub async fn create_container(
        &self,
        threads_user_id: &str,
        input: &CreateThreadsContainerRequest,
    ) -> Result<ThreadsIdResponse, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "threads_user_id", threads_user_id)?;
        let mut params = vec![("media_type", input.media_type.as_str().to_string())];
        if let Some(t) = &input.text {
            params.push(("text", t.clone()));
        }
        if let Some(img) = &input.image_url {
            params.push(("image_url", img.clone()));
        }
        if let Some(vid) = &input.video_url {
            params.push(("video_url", vid.clone()));
        }
        if let Some(reply) = &input.reply_to_id {
            params.push(("reply_to_id", reply.clone()));
        }
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/{uid}/threads", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_form_body(&params);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    /// Step 2 of the Threads two-step publish flow: publish a prepared container.
    pub async fn publish_container(
        &self,
        threads_user_id: &str,
        creation_id: &str,
    ) -> Result<ThreadsIdResponse, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "threads_user_id", threads_user_id)?;
        let cid = require_non_empty(PROVIDER, "creation_id", creation_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/{uid}/threads_publish", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_form_body(&[("creation_id", cid)]);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn list_posts(
        &self,
        threads_user_id: &str,
        limit: u8,
    ) -> Result<Vec<ThreadsPost>, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "threads_user_id", threads_user_id)?;
        let clamped = limit.clamp(1, 100);
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/{uid}/threads?fields=id,text,media_type,permalink,timestamp&limit={clamped}",
                self.api_origin
            ),
        )
        .with_bearer_auth(&self.access_token);
        let list: ThreadsDataList<ThreadsPost> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(list.data)
    }

    pub async fn delete_post(&self, post_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let req = HttpRequest::new(HttpMethod::Delete, format!("{}/{id}", self.api_origin))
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
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn two_step_publish_flow_and_webhook_verification() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": "container_1" })),
            HttpResponse::json_ok(json!({ "id": "thread_99" })),
        ]));
        let client = ThreadsClient::new("threads-token", mock.clone()).unwrap();
        let container = client
            .create_container(
                "user_1",
                &CreateThreadsContainerRequest {
                    media_type: ThreadsMediaType::Text,
                    text: Some("New release!".into()),
                    image_url: None,
                    video_url: None,
                    reply_to_id: None,
                },
            )
            .await
            .unwrap();
        let published = client
            .publish_container("user_1", &container.id)
            .await
            .unwrap();
        assert_eq!(published.id, "thread_99");

        let body = br#"{"object":"threads","entry":[]}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"app-secret", body)));
        assert!(verify_threads_webhook_signature("app-secret", &sig, body).is_ok());
        assert!(verify_threads_webhook_signature("wrong-secret", &sig, body).is_err());
    }
}
