use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "owncast";

pub const OWNCAST_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::EngagementRead,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OwncastStatus {
    pub online: bool,
    #[serde(rename = "viewerCount", default)]
    pub viewer_count: u64,
    #[serde(rename = "streamTitle")]
    pub stream_title: Option<String>,
}

#[derive(Clone)]
pub struct OwncastClient {
    base_url: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl OwncastClient {
    pub fn new(
        base_url: &str,
        access_token: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            base_url: origin,
            access_token: tok,
            transport,
        })
    }

    pub async fn get_status(&self) -> Result<OwncastStatus, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/api/status", self.base_url));
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn send_chat_message(&self, body: &str) -> Result<(), IntegrationError> {
        let msg = require_non_empty(PROVIDER, "body", body)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/integrations/chat/send", self.base_url),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, &serde_json::json!({ "body": msg }))?;
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn set_stream_title(&self, title: &str) -> Result<(), IntegrationError> {
        let t = require_non_empty(PROVIDER, "title", title)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/admin/config/streamtitle", self.base_url),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, &serde_json::json!({ "value": t }))?;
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
    async fn checks_status_and_sends_chat() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "online": true, "viewerCount": 14, "streamTitle": "Studio Live" }),
            ),
            HttpResponse::json_ok(json!({ "success": true })),
        ]));
        let client =
            OwncastClient::new("https://live.creator.example", "own-tok", false, mock).unwrap();
        let st = client.get_status().await.unwrap();
        assert!(st.online);
        client.send_chat_message("Welcome!").await.unwrap();
    }
}
