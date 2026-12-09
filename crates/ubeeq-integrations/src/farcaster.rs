use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "farcaster";
const DEFAULT_HUB_ORIGIN: &str = "https://hub.pinata.cloud";

pub const FARCASTER_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::EngagementRead,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct HubMessagesEnvelope {
    #[serde(default)]
    messages: Vec<FarcasterMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FarcasterMessage {
    pub hash: String,
    pub data: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct FarcasterHubClient {
    origin: String,
    transport: Arc<dyn HttpTransport>,
}

impl FarcasterHubClient {
    pub fn new(
        hub_url: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = match hub_url.filter(|s| !s.trim().is_empty()) {
            Some(url) => validate_public_https_origin(PROVIDER, url)?,
            None => DEFAULT_HUB_ORIGIN.to_string(),
        };
        Ok(Self { origin, transport })
    }

    pub async fn list_casts_by_fid(
        &self,
        fid: u64,
        page_size: u8,
    ) -> Result<Vec<FarcasterMessage>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/v1/castsByFid?fid={fid}&pageSize={}",
                self.origin,
                page_size.clamp(1, 100)
            ),
        );
        let env: HubMessagesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.messages)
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
    async fn lists_casts_by_fid() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "messages": [{ "hash": "0xabc", "data": { "type": "MESSAGE_TYPE_CAST_ADD" } }]
        }))]));
        let client = FarcasterHubClient::new(None, mock).unwrap();
        assert_eq!(
            client.list_casts_by_fid(123, 10).await.unwrap()[0].hash,
            "0xabc"
        );
    }
}
