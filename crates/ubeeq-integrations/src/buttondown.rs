use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "buttondown";
const BUTTONDOWN_API_ORIGIN: &str = "https://api.buttondown.com/v1";

pub const BUTTONDOWN_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct ButtondownList<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ButtondownSubscriber {
    pub id: String,
    pub email_address: String,
    #[serde(rename = "type")]
    pub subscriber_type: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateButtondownSubscriberRequest {
    pub email_address: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ButtondownEmail {
    pub id: String,
    pub subject: String,
    pub status: Option<String>,
    pub absolute_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateButtondownEmailRequest {
    pub subject: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Verifies Buttondown `X-Buttondown-Signature` (hex HMAC-SHA256) in constant time.
pub fn verify_buttondown_webhook_signature(
    signing_key: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "signing_key", signing_key)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Buttondown-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "buttondown webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct ButtondownClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl ButtondownClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: BUTTONDOWN_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("authorization", format!("Token {}", self.api_key))
    }

    pub async fn list_subscribers(&self) -> Result<Vec<ButtondownSubscriber>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "subscribers");
        let list: ButtondownList<ButtondownSubscriber> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(list.results)
    }

    pub async fn create_subscriber(
        &self,
        payload: &CreateButtondownSubscriberRequest,
    ) -> Result<ButtondownSubscriber, IntegrationError> {
        require_non_empty(PROVIDER, "email_address", &payload.email_address)?;
        let req = self
            .authed(HttpMethod::Post, "subscribers")
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_email(
        &self,
        payload: &CreateButtondownEmailRequest,
    ) -> Result<ButtondownEmail, IntegrationError> {
        require_non_empty(PROVIDER, "subject", &payload.subject)?;
        let req = self
            .authed(HttpMethod::Post, "emails")
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_email(&self, email_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "email_id", email_id)?;
        let req = self.authed(HttpMethod::Delete, &format!("emails/{id}"));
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
    async fn creates_subscriber_email_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "id": "sub-1", "email_address": "a@example.com", "tags": ["vip"] }),
            ),
            HttpResponse::json_ok(json!({ "id": "em-1", "subject": "Issue 1", "status": "draft" })),
        ]));
        let client = ButtondownClient::new("bd-key", mock).unwrap();
        let sub = client
            .create_subscriber(&CreateButtondownSubscriberRequest {
                email_address: "a@example.com".into(),
                tags: vec!["vip".into()],
                notes: None,
            })
            .await
            .unwrap();
        assert_eq!(sub.id, "sub-1");
        let email = client
            .create_email(&CreateButtondownEmailRequest {
                subject: "Issue 1".into(),
                body: "Hello".into(),
                status: Some("draft".into()),
            })
            .await
            .unwrap();
        assert_eq!(email.id, "em-1");

        let body = br#"{"event_type":"subscriber.created"}"#;
        let sig = hex_encode(&hmac_sha256(b"bd-sec", body));
        assert!(verify_buttondown_webhook_signature("bd-sec", &sig, body).is_ok());
        assert!(verify_buttondown_webhook_signature("bad", &sig, body).is_err());
    }
}
