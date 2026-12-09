use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "dev_community";
const DEV_API_ORIGIN: &str = "https://dev.to/api";

pub const DEV_COMMUNITY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevArticle {
    pub id: u64,
    pub title: String,
    pub url: Option<String>,
    pub published: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateDevArticleRequest {
    pub title: String,
    pub body_markdown: String,
    pub published: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_url: Option<String>,
}

#[derive(Clone)]
pub struct DevCommunityClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl DevCommunityClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: DEV_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("api-key", self.api_key.clone())
            .with_header("accept", "application/vnd.forem.api-v1+json")
    }

    pub async fn list_my_articles(
        &self,
        page: u32,
        per_page: u8,
    ) -> Result<Vec<DevArticle>, IntegrationError> {
        let req = self.authed(
            HttpMethod::Get,
            &format!(
                "articles/me/all?page={}&per_page={}",
                page.max(1),
                per_page.clamp(1, 100)
            ),
        );
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_article(
        &self,
        payload: &CreateDevArticleRequest,
    ) -> Result<DevArticle, IntegrationError> {
        require_non_empty(PROVIDER, "title", &payload.title)?;
        let req = self
            .authed(HttpMethod::Post, "articles")
            .with_json_body(PROVIDER, &serde_json::json!({ "article": payload }))?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn update_article(
        &self,
        article_id: u64,
        payload: &CreateDevArticleRequest,
    ) -> Result<DevArticle, IntegrationError> {
        let req = self
            .authed(HttpMethod::Put, &format!("articles/{article_id}"))
            .with_json_body(PROVIDER, &serde_json::json!({ "article": payload }))?;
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
    async fn creates_and_lists_articles() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "id": 88, "title": "Intro to Ubeeq", "published": true }),
            ),
            HttpResponse::json_ok(
                json!([{ "id": 88, "title": "Intro to Ubeeq", "published": true }]),
            ),
        ]));
        let client = DevCommunityClient::new("dev-key", mock).unwrap();
        let created = client
            .create_article(&CreateDevArticleRequest {
                title: "Intro to Ubeeq".into(),
                body_markdown: "# Hello".into(),
                published: true,
                tags: vec!["rust".into()],
                canonical_url: None,
            })
            .await
            .unwrap();
        assert_eq!(created.id, 88);
        let list = client.list_my_articles(1, 20).await.unwrap();
        assert_eq!(list.len(), 1);
    }
}
