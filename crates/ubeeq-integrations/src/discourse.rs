use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "discourse";

pub const DISCOURSE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoursePost {
    pub id: u64,
    pub topic_id: u64,
    pub topic_slug: Option<String>,
}

/// Verifies Discourse `X-Discourse-Event-Signature` (`sha256=<hex>`) in constant time.
pub fn verify_discourse_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::WebhookVerification,
                Some(401),
                "missing sha256= prefix in X-Discourse-Event-Signature",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Discourse-Event-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Discourse webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct DiscourseClient {
    base_url: String,
    api_key: String,
    api_username: String,
    transport: Arc<dyn HttpTransport>,
}

impl DiscourseClient {
    pub fn new(
        base_url: &str,
        api_key: &str,
        api_username: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let user = require_non_empty(PROVIDER, "api_username", api_username)?;
        Ok(Self {
            base_url: origin,
            api_key: key,
            api_username: user,
            transport,
        })
    }

    pub async fn create_topic(
        &self,
        title: &str,
        raw: &str,
        category_id: Option<u64>,
    ) -> Result<DiscoursePost, IntegrationError> {
        let t = require_non_empty(PROVIDER, "title", title)?;
        let body = require_non_empty(PROVIDER, "raw", raw)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/posts.json", self.base_url))
            .with_header("api-key", self.api_key.clone())
            .with_header("api-username", self.api_username.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "title": t, "raw": body, "category": category_id }),
            )?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_post(&self, post_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/posts/{post_id}.json", self.base_url),
        )
        .with_header("api-key", self.api_key.clone())
        .with_header("api-username", self.api_username.clone());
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
    async fn creates_topic_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": 100, "topic_id": 12, "topic_slug": "welcome"
        }))]));
        let client =
            DiscourseClient::new("https://forum.creator.example", "dk", "system", false, mock)
                .unwrap();
        let post = client
            .create_topic("Welcome", "Hello community!", Some(1))
            .await
            .unwrap();
        assert_eq!(post.topic_id, 12);

        let body = br#"{"post":{"id":100}}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"dc-sec", body)));
        assert!(verify_discourse_webhook_signature("dc-sec", &sig, body).is_ok());
        assert!(verify_discourse_webhook_signature("bad", &sig, body).is_err());
    }
}
