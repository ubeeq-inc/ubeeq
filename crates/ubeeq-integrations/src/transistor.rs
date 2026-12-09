use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "transistor";
const TRANSISTOR_API_ORIGIN: &str = "https://api.transistor.fm/v1";

pub const TRANSISTOR_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct TransistorEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransistorResource {
    pub id: String,
    #[serde(rename = "type")]
    pub resource_type: String,
    pub attributes: serde_json::Value,
}

#[derive(Clone)]
pub struct TransistorClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl TransistorClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: TRANSISTOR_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("x-api-key", self.api_key.clone())
    }

    pub async fn list_shows(&self) -> Result<Vec<TransistorResource>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "shows");
        let env: TransistorEnvelope<Vec<TransistorResource>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn add_private_subscriber(
        &self,
        show_id: &str,
        email: &str,
    ) -> Result<TransistorResource, IntegrationError> {
        let sid = require_non_empty(PROVIDER, "show_id", show_id)?;
        let em = require_non_empty(PROVIDER, "email", email)?;
        let req = self
            .authed(HttpMethod::Post, "subscribers")
            .with_form_body(&[("show_id", sid), ("email", em)]);
        let env: TransistorEnvelope<TransistorResource> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn remove_private_subscriber(
        &self,
        show_id: &str,
        email: &str,
    ) -> Result<(), IntegrationError> {
        let sid = require_non_empty(PROVIDER, "show_id", show_id)?;
        let em = require_non_empty(PROVIDER, "email", email)?;
        let req = self
            .authed(HttpMethod::Delete, "subscribers")
            .with_form_body(&[("show_id", sid), ("email", em)]);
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
    async fn lists_shows_and_manages_private_subscriber() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "data": [{ "id": "show1", "type": "show", "attributes": { "title": "Creator Pod" } }] }),
            ),
            HttpResponse::json_ok(
                json!({ "data": { "id": "sub1", "type": "subscriber", "attributes": { "email": "member@example.com" } } }),
            ),
            HttpResponse {
                status: 200,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = TransistorClient::new("tr-key", mock).unwrap();
        assert_eq!(client.list_shows().await.unwrap()[0].id, "show1");
        let sub = client
            .add_private_subscriber("show1", "member@example.com")
            .await
            .unwrap();
        assert_eq!(sub.id, "sub1");
        client
            .remove_private_subscriber("show1", "member@example.com")
            .await
            .unwrap();
    }
}
