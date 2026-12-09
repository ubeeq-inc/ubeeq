use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "steam";
const STEAM_API_ORIGIN: &str = "https://api.steampowered.com";

pub const STEAM_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteamNewsItem {
    pub gid: String,
    pub title: String,
    pub url: Option<String>,
}

#[derive(Clone)]
pub struct SteamClient {
    api_origin: String,
    web_api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl SteamClient {
    pub fn new(
        web_api_key: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "web_api_key", web_api_key)?;
        Ok(Self {
            api_origin: STEAM_API_ORIGIN.to_string(),
            web_api_key: key,
            transport,
        })
    }

    pub async fn get_app_news(
        &self,
        app_id: u64,
        count: u8,
    ) -> Result<Vec<SteamNewsItem>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/ISteamNews/GetNewsForApp/v2/?appid={app_id}&count={}",
                self.api_origin,
                count.clamp(1, 50)
            ),
        );
        let body: serde_json::Value = self.send_checked(req).await?.parse_json(PROVIDER)?;
        let items = body
            .pointer("/appnews/newsitems")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]));
        Ok(serde_json::from_value(items).unwrap_or_default())
    }

    pub async fn get_player_summaries(
        &self,
        steam_ids: &[&str],
    ) -> Result<serde_json::Value, IntegrationError> {
        let joined = steam_ids.join(",");
        require_non_empty(PROVIDER, "steam_ids", &joined)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/ISteamUser/GetPlayerSummaries/v2/?key={}&steamids={joined}",
                self.api_origin, self.web_api_key
            ),
        );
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
    async fn fetches_app_news() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "appnews": { "newsitems": [{ "gid": "1", "title": "Patch 1.2" }] }
        }))]));
        let client = SteamClient::new("steam-key", mock).unwrap();
        assert_eq!(
            client.get_app_news(440, 5).await.unwrap()[0].title,
            "Patch 1.2"
        );
    }
}
