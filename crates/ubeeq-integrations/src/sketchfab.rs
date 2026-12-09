use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "sketchfab";
const SKETCHFAB_API_ORIGIN: &str = "https://api.sketchfab.com/v3";

pub const SKETCHFAB_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct SketchfabResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SketchfabModel {
    pub uid: String,
    pub name: String,
    #[serde(rename = "viewerUrl")]
    pub viewer_url: Option<String>,
    #[serde(rename = "isDownloadable", default)]
    pub is_downloadable: bool,
}

#[derive(Clone)]
pub struct SketchfabClient {
    api_origin: String,
    token: String,
    transport: Arc<dyn HttpTransport>,
}

impl SketchfabClient {
    pub fn new(token: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "token", token)?;
        Ok(Self {
            api_origin: SKETCHFAB_API_ORIGIN.to_string(),
            token: tok,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("authorization", format!("Token {}", self.token))
    }

    pub async fn list_my_models(&self) -> Result<Vec<SketchfabModel>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "me/models");
        let env: SketchfabResults<SketchfabModel> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn get_model(&self, uid: &str) -> Result<SketchfabModel, IntegrationError> {
        let id = require_non_empty(PROVIDER, "uid", uid)?;
        let req = self.authed(HttpMethod::Get, &format!("models/{id}"));
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_model(&self, uid: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "uid", uid)?;
        let req = self.authed(HttpMethod::Delete, &format!("models/{id}"));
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
    async fn lists_and_deletes_models() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "results": [{ "uid": "m1", "name": "Bust 3D", "isDownloadable": true }] }),
            ),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = SketchfabClient::new("sf-tok", mock).unwrap();
        let models = client.list_my_models().await.unwrap();
        assert_eq!(models[0].uid, "m1");
        client.delete_model("m1").await.unwrap();
    }
}
