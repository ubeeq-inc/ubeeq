use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "postal";

pub const POSTAL_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct SendPostalMessageRequest {
    pub to: Vec<String>,
    pub from: String,
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plain_body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html_body: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct PostalEnvelope<T> {
    status: String,
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostalMessageResult {
    pub message_id: String,
}

/// Self-hosted Postal MTA HTTP API client (`X-Server-API-Key`).
#[derive(Clone)]
pub struct PostalClient {
    base_url: String,
    server_api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl PostalClient {
    pub fn new(
        base_url: &str,
        server_api_key: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let key = require_non_empty(PROVIDER, "server_api_key", server_api_key)?;
        Ok(Self {
            base_url: origin,
            server_api_key: key,
            transport,
        })
    }

    pub async fn send_message(
        &self,
        payload: &SendPostalMessageRequest,
    ) -> Result<PostalMessageResult, IntegrationError> {
        require_non_empty(PROVIDER, "from", &payload.from)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/v1/send/message", self.base_url),
        )
        .with_header("x-server-api-key", self.server_api_key.clone())
        .with_json_body(PROVIDER, payload)?;
        let env: PostalEnvelope<PostalMessageResult> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        if env.status != "success" {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                format!("postal returned status={}", env.status),
            ));
        }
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
    async fn sends_message_via_self_hosted_postal() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "status": "success", "data": { "message_id": "pst-1" }
        }))]));
        let client =
            PostalClient::new("https://postal.creator.example", "pst-key", false, mock).unwrap();
        let res = client
            .send_message(&SendPostalMessageRequest {
                to: vec!["fan@example.com".into()],
                from: "studio@creator.example".into(),
                subject: "Welcome".into(),
                plain_body: Some("Hello!".into()),
                html_body: None,
            })
            .await
            .unwrap();
        assert_eq!(res.message_id, "pst-1");
    }
}
