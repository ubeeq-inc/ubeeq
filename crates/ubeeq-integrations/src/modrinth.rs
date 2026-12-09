use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "modrinth";
const MODRINTH_API_ORIGIN: &str = "https://api.modrinth.com/v2";

pub const MODRINTH_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModrinthProject {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub status: Option<String>,
    #[serde(default)]
    pub downloads: u64,
}

#[derive(Clone)]
pub struct ModrinthClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ModrinthClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: MODRINTH_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_user_projects(
        &self,
        username_or_id: &str,
    ) -> Result<Vec<ModrinthProject>, IntegrationError> {
        let u = require_non_empty(PROVIDER, "username_or_id", username_or_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/user/{u}/projects", self.api_origin),
        )
        .with_header("authorization", self.access_token.clone())
        .with_header("user-agent", "ubeeq-integrations/0.1");
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_project(&self, project_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "project_id", project_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/project/{id}", self.api_origin),
        )
        .with_header("authorization", self.access_token.clone())
        .with_header("user-agent", "ubeeq-integrations/0.1");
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
    async fn lists_and_deletes_projects() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!([{ "id": "p1", "slug": "cool-mod", "title": "Cool Mod", "downloads": 500 }]),
            ),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = ModrinthClient::new("mrp_tok", mock).unwrap();
        assert_eq!(
            client.list_user_projects("dev").await.unwrap()[0].downloads,
            500
        );
        client.delete_project("p1").await.unwrap();
    }
}
