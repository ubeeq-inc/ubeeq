use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "beehiiv";
const BEEHIIV_API_ORIGIN: &str = "https://api.beehiiv.com/v2";

pub const BEEHIIV_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct BeehiivEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BeehiivSubscription {
    pub id: String,
    pub email: String,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateBeehiivSubscriptionRequest {
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactivate_existing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_welcome_email: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BeehiivPost {
    pub id: String,
    pub title: String,
    pub status: Option<String>,
    pub web_url: Option<String>,
}

#[derive(Clone)]
pub struct BeehiivClient {
    api_origin: String,
    api_key: String,
    publication_id: String,
    transport: Arc<dyn HttpTransport>,
}

impl BeehiivClient {
    pub fn new(
        api_key: &str,
        publication_id: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let pub_id = require_non_empty(PROVIDER, "publication_id", publication_id)?;
        Ok(Self {
            api_origin: BEEHIIV_API_ORIGIN.to_string(),
            api_key: key,
            publication_id: pub_id,
            transport,
        })
    }

    fn pub_url(&self, suffix: &str) -> String {
        format!(
            "{}/publications/{}/{suffix}",
            self.api_origin, self.publication_id
        )
    }

    pub async fn create_subscription(
        &self,
        payload: &CreateBeehiivSubscriptionRequest,
    ) -> Result<BeehiivSubscription, IntegrationError> {
        require_non_empty(PROVIDER, "email", &payload.email)?;
        let req = HttpRequest::new(HttpMethod::Post, self.pub_url("subscriptions"))
            .with_bearer_auth(&self.api_key)
            .with_json_body(PROVIDER, payload)?;
        let env: BeehiivEnvelope<BeehiivSubscription> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn list_posts(&self, limit: u8) -> Result<Vec<BeehiivPost>, IntegrationError> {
        let clamped = limit.clamp(1, 100);
        let req = HttpRequest::new(
            HttpMethod::Get,
            self.pub_url(&format!("posts?limit={clamped}")),
        )
        .with_bearer_auth(&self.api_key);
        let env: BeehiivEnvelope<Vec<BeehiivPost>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn delete_post(&self, post_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let req = HttpRequest::new(HttpMethod::Delete, self.pub_url(&format!("posts/{id}")))
            .with_bearer_auth(&self.api_key);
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
    async fn subscribes_and_lists_posts() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "data": { "id": "sub_1", "email": "r@example.com", "status": "active" } }),
            ),
            HttpResponse::json_ok(
                json!({ "data": [{ "id": "post_1", "title": "Weekly", "status": "confirmed" }] }),
            ),
        ]));
        let client = BeehiivClient::new("bh_key", "pub_123", mock).unwrap();
        let sub = client
            .create_subscription(&CreateBeehiivSubscriptionRequest {
                email: "r@example.com".into(),
                reactivate_existing: Some(true),
                send_welcome_email: Some(false),
            })
            .await
            .unwrap();
        assert_eq!(sub.id, "sub_1");
        let posts = client.list_posts(10).await.unwrap();
        assert_eq!(posts[0].id, "post_1");
    }
}
