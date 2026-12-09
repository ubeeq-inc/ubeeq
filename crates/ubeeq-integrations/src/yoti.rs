use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "yoti";
const YOTI_API_ORIGIN: &str = "https://api.yoti.com/idverify/v1";

pub const YOTI_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct YotiSession {
    pub session_id: String,
    pub client_session_token: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone)]
pub struct YotiClient {
    api_origin: String,
    sdk_id: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl YotiClient {
    pub fn new(
        sdk_id: &str,
        auth_header: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let sid = require_non_empty(PROVIDER, "sdk_id", sdk_id)?;
        let auth = require_non_empty(PROVIDER, "auth_header", auth_header)?;
        Ok(Self {
            api_origin: YOTI_API_ORIGIN.to_string(),
            sdk_id: sid,
            auth_header: auth,
            transport,
        })
    }

    pub async fn create_session(
        &self,
        spec: &serde_json::Value,
    ) -> Result<YotiSession, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/sessions?sdkId={}", self.api_origin, self.sdk_id),
        )
        .with_header("authorization", self.auth_header.clone())
        .with_json_body(PROVIDER, spec)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_session(&self, session_id: &str) -> Result<YotiSession, IntegrationError> {
        let id = require_non_empty(PROVIDER, "session_id", session_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/sessions/{id}?sdkId={}", self.api_origin, self.sdk_id),
        )
        .with_header("authorization", self.auth_header.clone());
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
    async fn creates_and_reads_age_verification_session() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "session_id": "ys1", "client_session_token": "tok", "state": "ONGOING" }),
            ),
            HttpResponse::json_ok(json!({ "session_id": "ys1", "state": "COMPLETED" })),
        ]));
        let client = YotiClient::new("sdk-1", "Bearer sig", mock).unwrap();
        assert_eq!(
            client
                .create_session(&json!({ "requested_checks": [] }))
                .await
                .unwrap()
                .session_id,
            "ys1"
        );
        assert_eq!(
            client.get_session("ys1").await.unwrap().state.as_deref(),
            Some("COMPLETED")
        );
    }
}
