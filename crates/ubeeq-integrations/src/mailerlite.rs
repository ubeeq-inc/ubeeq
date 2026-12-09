use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mailerlite";
const MAILERLITE_API_ORIGIN: &str = "https://connect.mailerlite.com/api";

pub const MAILERLITE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct MailerLiteEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailerLiteSubscriber {
    pub id: String,
    pub email: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpsertMailerLiteSubscriberRequest {
    pub email: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Verifies MailerLite `Signature` header (hex HMAC-SHA256) in constant time.
pub fn verify_mailerlite_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in MailerLite Signature header",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "mailerlite webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct MailerLiteClient {
    api_origin: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl MailerLiteClient {
    pub fn new(
        api_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: MAILERLITE_API_ORIGIN.to_string(),
            api_token: token,
            transport,
        })
    }

    pub async fn upsert_subscriber(
        &self,
        payload: &UpsertMailerLiteSubscriberRequest,
    ) -> Result<MailerLiteSubscriber, IntegrationError> {
        require_non_empty(PROVIDER, "email", &payload.email)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/subscribers", self.api_origin))
            .with_bearer_auth(&self.api_token)
            .with_json_body(PROVIDER, payload)?;
        let env: MailerLiteEnvelope<MailerLiteSubscriber> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn delete_subscriber(&self, subscriber_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "subscriber_id", subscriber_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/subscribers/{id}", self.api_origin),
        )
        .with_bearer_auth(&self.api_token);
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
    async fn upserts_subscriber_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "id": "ml-1", "email": "sub@example.com", "status": "active" }
        }))]));
        let client = MailerLiteClient::new("ml-tok", mock).unwrap();
        let sub = client
            .upsert_subscriber(&UpsertMailerLiteSubscriberRequest {
                email: "sub@example.com".into(),
                groups: vec!["g1".into()],
                status: Some("active".into()),
            })
            .await
            .unwrap();
        assert_eq!(sub.id, "ml-1");

        let body = br#"{"events":[]}"#;
        let sig = hex_encode(&hmac_sha256(b"ml-sec", body));
        assert!(verify_mailerlite_webhook_signature("ml-sec", &sig, body).is_ok());
        assert!(verify_mailerlite_webhook_signature("bad", &sig, body).is_err());
    }
}
