use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "civitai";
const CIVITAI_API_ORIGIN: &str = "https://civitai.com/api/v1";

pub const CIVITAI_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct CivitaiItems<T> {
    items: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CivitaiModel {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type")]
    pub model_type: Option<String>,
    #[serde(default)]
    pub nsfw: bool,
}

#[derive(Clone)]
pub struct CivitaiClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl CivitaiClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: CIVITAI_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn list_creator_models(
        &self,
        username: &str,
        limit: u8,
    ) -> Result<Vec<CivitaiModel>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/models?username={user}&limit={}",
                self.api_origin,
                limit.clamp(1, 100)
            ),
        )
        .with_bearer_auth(&self.api_key);
        let env: CivitaiItems<CivitaiModel> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.items)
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
    async fn lists_creator_models() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "items": [{ "id": 77, "name": "Watercolor LoRA", "type": "LORA", "nsfw": false }]
        }))]));
        let client = CivitaiClient::new("civ-key", mock).unwrap();
        assert_eq!(
            client.list_creator_models("maker", 10).await.unwrap()[0].id,
            77
        );
    }
}
