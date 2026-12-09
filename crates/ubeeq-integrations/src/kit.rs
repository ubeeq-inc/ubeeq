use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "kit";
const KIT_API_ORIGIN: &str = "https://api.kit.com/v4";

pub const KIT_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct KitSubscribersEnvelope {
    subscribers: Vec<KitSubscriber>,
}

#[derive(Debug, Clone, Deserialize)]
struct KitSubscriberEnvelope {
    subscriber: KitSubscriber,
}

#[derive(Debug, Clone, Deserialize)]
struct KitBroadcastEnvelope {
    broadcast: KitBroadcast,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitSubscriber {
    pub id: u64,
    pub email_address: String,
    pub first_name: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpsertKitSubscriberRequest {
    pub email_address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitBroadcast {
    pub id: u64,
    pub subject: String,
    pub send_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateKitBroadcastRequest {
    pub subject: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public: Option<bool>,
}

#[derive(Clone)]
pub struct KitClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl KitClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: KIT_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("x-kit-api-key", self.api_key.clone())
    }

    pub async fn list_subscribers(&self) -> Result<Vec<KitSubscriber>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "subscribers");
        let env: KitSubscribersEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.subscribers)
    }

    pub async fn upsert_subscriber(
        &self,
        payload: &UpsertKitSubscriberRequest,
    ) -> Result<KitSubscriber, IntegrationError> {
        require_non_empty(PROVIDER, "email_address", &payload.email_address)?;
        let req = self
            .authed(HttpMethod::Post, "subscribers")
            .with_json_body(PROVIDER, payload)?;
        let env: KitSubscriberEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.subscriber)
    }

    pub async fn tag_subscriber(
        &self,
        tag_id: u64,
        subscriber_id: u64,
    ) -> Result<KitSubscriber, IntegrationError> {
        let req = self.authed(
            HttpMethod::Post,
            &format!("tags/{tag_id}/subscribers/{subscriber_id}"),
        );
        let env: KitSubscriberEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.subscriber)
    }

    pub async fn create_broadcast(
        &self,
        payload: &CreateKitBroadcastRequest,
    ) -> Result<KitBroadcast, IntegrationError> {
        require_non_empty(PROVIDER, "subject", &payload.subject)?;
        let req = self
            .authed(HttpMethod::Post, "broadcasts")
            .with_json_body(PROVIDER, payload)?;
        let env: KitBroadcastEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.broadcast)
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
    async fn upserts_tags_and_creates_broadcast() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "subscriber": { "id": 10, "email_address": "f@example.com", "state": "active" } }),
            ),
            HttpResponse::json_ok(
                json!({ "subscriber": { "id": 10, "email_address": "f@example.com", "state": "active" } }),
            ),
            HttpResponse::json_ok(json!({ "broadcast": { "id": 99, "subject": "New Drop" } })),
        ]));
        let client = KitClient::new("kit_key", mock).unwrap();
        let sub = client
            .upsert_subscriber(&UpsertKitSubscriberRequest {
                email_address: "f@example.com".into(),
                first_name: Some("Fan".into()),
                state: Some("active".into()),
            })
            .await
            .unwrap();
        assert_eq!(sub.id, 10);
        client.tag_subscriber(5, 10).await.unwrap();
        let bc = client
            .create_broadcast(&CreateKitBroadcastRequest {
                subject: "New Drop".into(),
                content: "<p>Out now</p>".into(),
                description: None,
                public: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(bc.id, 99);
    }
}
