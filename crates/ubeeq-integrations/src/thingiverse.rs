use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "thingiverse";
const THINGIVERSE_API_ORIGIN: &str = "https://api.thingiverse.com";

pub const THINGIVERSE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct ThingiverseThing {
    pub id: u64,
    pub name: String,
    pub public_url: Option<String>,
    pub license: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateThingiverseThingRequest {
    pub name: String,
    pub license: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone)]
pub struct ThingiverseClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl ThingiverseClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: THINGIVERSE_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_user_things(
        &self,
        username: &str,
    ) -> Result<Vec<ThingiverseThing>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/users/{user}/things", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_thing(
        &self,
        payload: &CreateThingiverseThingRequest,
    ) -> Result<ThingiverseThing, IntegrationError> {
        require_non_empty(PROVIDER, "name", &payload.name)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/things/", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_thing(&self, thing_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/things/{thing_id}", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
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
    async fn creates_and_deletes_thing() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": 808, "name": "Mini Figurine", "license": "cc" })),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = ThingiverseClient::new("tv-tok", mock).unwrap();
        let thing = client
            .create_thing(&CreateThingiverseThingRequest {
                name: "Mini Figurine".into(),
                license: "cc".into(),
                category: "Art".into(),
                description: None,
            })
            .await
            .unwrap();
        assert_eq!(thing.id, 808);
        client.delete_thing(808).await.unwrap();
    }
}
