use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mixcloud";
const MIXCLOUD_API_ORIGIN: &str = "https://api.mixcloud.com";

pub const MIXCLOUD_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct MixcloudList<T> {
    data: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MixcloudCloudcast {
    pub key: String,
    pub name: String,
    pub url: Option<String>,
    #[serde(default)]
    pub play_count: u64,
}

#[derive(Clone)]
pub struct MixcloudClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl MixcloudClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: MIXCLOUD_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_user_cloudcasts(
        &self,
        username: &str,
        limit: u8,
    ) -> Result<Vec<MixcloudCloudcast>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/{user}/cloudcasts/?limit={}&access_token={}",
                self.api_origin,
                limit.clamp(1, 100),
                self.access_token
            ),
        );
        let env: MixcloudList<MixcloudCloudcast> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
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
    async fn lists_user_cloudcasts() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": [{ "key": "/dj/set-1/", "name": "Late Night Set", "play_count": 320 }]
        }))]));
        let client = MixcloudClient::new("mc-tok", mock).unwrap();
        let list = client.list_user_cloudcasts("dj", 10).await.unwrap();
        assert_eq!(list[0].play_count, 320);
    }
}
