use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "postmark";
const POSTMARK_API_ORIGIN: &str = "https://api.postmarkapp.com";

pub const POSTMARK_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize)]
pub struct SendPostmarkEmailRequest {
    #[serde(rename = "From")]
    pub from: String,
    #[serde(rename = "To")]
    pub to: String,
    #[serde(rename = "Subject")]
    pub subject: String,
    #[serde(rename = "HtmlBody", skip_serializing_if = "Option::is_none")]
    pub html_body: Option<String>,
    #[serde(rename = "TextBody", skip_serializing_if = "Option::is_none")]
    pub text_body: Option<String>,
    #[serde(rename = "MessageStream", skip_serializing_if = "Option::is_none")]
    pub message_stream: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostmarkSendResponse {
    #[serde(rename = "MessageID")]
    pub message_id: String,
    #[serde(rename = "ErrorCode", default)]
    pub error_code: i32,
}

#[derive(Clone)]
pub struct PostmarkClient {
    api_origin: String,
    server_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PostmarkClient {
    pub fn new(
        server_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "server_token", server_token)?;
        Ok(Self {
            api_origin: POSTMARK_API_ORIGIN.to_string(),
            server_token: tok,
            transport,
        })
    }

    pub async fn send_email(
        &self,
        payload: &SendPostmarkEmailRequest,
    ) -> Result<PostmarkSendResponse, IntegrationError> {
        require_non_empty(PROVIDER, "from", &payload.from)?;
        require_non_empty(PROVIDER, "to", &payload.to)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/email", self.api_origin))
            .with_header("x-postmark-server-token", self.server_token.clone())
            .with_header("accept", "application/json")
            .with_json_body(PROVIDER, payload)?;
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
    async fn sends_transactional_email() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "MessageID": "pm-123", "ErrorCode": 0
        }))]));
        let client = PostmarkClient::new("pm-tok", mock).unwrap();
        let res = client
            .send_email(&SendPostmarkEmailRequest {
                from: "no-reply@example.com".into(),
                to: "buyer@example.com".into(),
                subject: "Order confirmed".into(),
                html_body: None,
                text_body: Some("Thanks!".into()),
                message_stream: Some("outbound".into()),
            })
            .await
            .unwrap();
        assert_eq!(res.message_id, "pm-123");
    }
}
