use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "picarto";
const PICARTO_API_ORIGIN: &str = "https://api.picarto.tv/api/v1";

pub const PICARTO_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::EngagementRead,
        IntegrationCapability::RemoteUpdate,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PicartoChannel {
    pub user_id: u64,
    pub name: String,
    pub title: Option<String>,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub adult: bool,
    #[serde(default)]
    pub viewers: u64,
}

#[derive(Clone)]
pub struct PicartoClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PicartoClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: PICARTO_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn get_channel_by_name(
        &self,
        name: &str,
    ) -> Result<PicartoChannel, IntegrationError> {
        let n = require_non_empty(PROVIDER, "name", name)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/channel/name/{n}", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn update_title(&self, title: &str) -> Result<(), IntegrationError> {
        let t = require_non_empty(PROVIDER, "title", title)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/user/title", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(PROVIDER, &serde_json::json!({ "title": t }))?;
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
    async fn fetches_channel_and_updates_title() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "user_id": 9, "name": "illustrator", "online": true, "adult": false, "viewers": 120 }),
            ),
            HttpResponse::json_ok(json!({ "status": "ok" })),
        ]));
        let client = PicartoClient::new("pic-tok", mock).unwrap();
        let ch = client.get_channel_by_name("illustrator").await.unwrap();
        assert!(ch.online);
        client.update_title("Painting live").await.unwrap();
    }
}
