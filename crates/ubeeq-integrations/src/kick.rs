use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "kick";
const KICK_API_ORIGIN: &str = "https://api.kick.com/public/v1";

pub const KICK_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::EngagementRead,
        IntegrationCapability::EngagementWrite,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct KickEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KickChannel {
    pub broadcaster_user_id: u64,
    pub slug: String,
    pub stream_title: Option<String>,
}

#[derive(Clone)]
pub struct KickClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl KickClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: KICK_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_channels(&self, slug: &str) -> Result<Vec<KickChannel>, IntegrationError> {
        let s = require_non_empty(PROVIDER, "slug", slug)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/channels?slug={s}", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        let env: KickEnvelope<Vec<KickChannel>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn send_chat_message(
        &self,
        broadcaster_user_id: u64,
        content: &str,
    ) -> Result<(), IntegrationError> {
        let text = require_non_empty(PROVIDER, "content", content)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/chat", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(
                PROVIDER,
                &serde_json::json!({
                    "broadcaster_user_id": broadcaster_user_id,
                    "content": text,
                    "type": "user"
                }),
            )?;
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
    async fn lists_channel_and_sends_chat() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "data": [{ "broadcaster_user_id": 7, "slug": "creator", "stream_title": "Live" }] }),
            ),
            HttpResponse::json_ok(json!({ "data": { "is_sent": true } })),
        ]));
        let client = KickClient::new("kick-tok", mock).unwrap();
        assert_eq!(
            client.list_channels("creator").await.unwrap()[0].broadcaster_user_id,
            7
        );
        client.send_chat_message(7, "Going live!").await.unwrap();
    }
}
