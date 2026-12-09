use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty, validate_self_hosted_origin,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "listmonk";

pub const LISTMONK_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct ListmonkData<T> {
    data: T,
}

#[derive(Debug, Clone, Deserialize)]
struct ListmonkResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListmonkSubscriber {
    pub id: u64,
    pub email: String,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateListmonkSubscriberRequest {
    pub email: String,
    pub name: String,
    pub status: String,
    pub lists: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribs: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preconfirm_subscriptions: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListmonkList {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type")]
    pub list_type: String,
    pub optin: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateListmonkCampaignRequest {
    pub name: String,
    pub subject: String,
    pub lists: Vec<u64>,
    #[serde(rename = "type")]
    pub campaign_type: String,
    pub content_type: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListmonkCampaign {
    pub id: u64,
    pub name: String,
    pub subject: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendListmonkTxRequest {
    pub subscriber_email: String,
    pub template_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}

#[derive(Clone)]
pub struct ListmonkClient {
    base_url: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl ListmonkClient {
    /// Creates a Listmonk client using Basic Auth (`username:password_or_token`).
    pub fn new(
        base_url: &str,
        username: &str,
        password_or_token: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let user = require_non_empty(PROVIDER, "username", username)?;
        let secret = require_non_empty(PROVIDER, "password_or_token", password_or_token)?;
        let encoded = BASE64.encode(format!("{user}:{secret}"));
        Ok(Self {
            base_url: origin,
            auth_header: format!("Basic {encoded}"),
            transport,
        })
    }

    pub async fn list_lists(&self) -> Result<Vec<ListmonkList>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/api/lists", self.base_url))
            .with_header("authorization", self.auth_header.clone());
        let env: ListmonkData<ListmonkResults<ListmonkList>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data.results)
    }

    pub async fn create_subscriber(
        &self,
        payload: &CreateListmonkSubscriberRequest,
    ) -> Result<ListmonkSubscriber, IntegrationError> {
        require_non_empty(PROVIDER, "email", &payload.email)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/subscribers", self.base_url),
        )
        .with_header("authorization", self.auth_header.clone())
        .with_json_body(PROVIDER, payload)?;
        let env: ListmonkData<ListmonkSubscriber> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn blocklist_subscriber(&self, subscriber_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Put,
            format!(
                "{}/api/subscribers/{subscriber_id}/blocklist",
                self.base_url
            ),
        )
        .with_header("authorization", self.auth_header.clone());
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn create_campaign(
        &self,
        payload: &CreateListmonkCampaignRequest,
    ) -> Result<ListmonkCampaign, IntegrationError> {
        require_non_empty(PROVIDER, "name", &payload.name)?;
        require_non_empty(PROVIDER, "subject", &payload.subject)?;
        if payload.lists.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "campaign requires at least one list id",
            ));
        }
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/campaigns", self.base_url))
            .with_header("authorization", self.auth_header.clone())
            .with_json_body(PROVIDER, payload)?;
        let env: ListmonkData<ListmonkCampaign> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn send_transactional(
        &self,
        payload: &SendListmonkTxRequest,
    ) -> Result<(), IntegrationError> {
        require_non_empty(PROVIDER, "subscriber_email", &payload.subscriber_email)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/tx", self.base_url))
            .with_header("authorization", self.auth_header.clone())
            .with_json_body(PROVIDER, payload)?;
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
    async fn manages_subscribers_campaigns_and_transactional_send() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "data": { "id": 7, "email": "fan@example.com", "name": "Fan", "status": "enabled" }
            })),
            HttpResponse::json_ok(json!({
                "data": { "id": 3, "name": "Launch", "subject": "New Work", "status": "draft" }
            })),
            HttpResponse::json_ok(json!({ "data": true })),
        ]));
        let client = ListmonkClient::new(
            "https://mail.creator.example",
            "apiuser",
            "apitoken",
            false,
            mock.clone(),
        )
        .unwrap();

        let sub = client
            .create_subscriber(&CreateListmonkSubscriberRequest {
                email: "fan@example.com".into(),
                name: "Fan".into(),
                status: "enabled".into(),
                lists: vec![1],
                attribs: None,
                preconfirm_subscriptions: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(sub.id, 7);

        let camp = client
            .create_campaign(&CreateListmonkCampaignRequest {
                name: "Launch".into(),
                subject: "New Work".into(),
                lists: vec![1],
                campaign_type: "regular".into(),
                content_type: "markdown".into(),
                body: "# Hello".into(),
            })
            .await
            .unwrap();
        assert_eq!(camp.status, "draft");

        client
            .send_transactional(&SendListmonkTxRequest {
                subscriber_email: "fan@example.com".into(),
                template_id: 2,
                data: Some(json!({ "code": "abc" })),
                content_type: Some("html".into()),
            })
            .await
            .unwrap();
        assert_eq!(mock.recorded_requests().len(), 3);
    }
}
