use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "micro_blog";
const MICRO_BLOG_ORIGIN: &str = "https://micro.blog";

pub const MICRO_BLOG_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct MicroBlogPost {
    pub url: Option<String>,
    pub name: Option<String>,
    pub content: Option<String>,
}

#[derive(Clone)]
pub struct MicroBlogClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl MicroBlogClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            origin: MICRO_BLOG_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    /// Publishes an entry via the open Micropub endpoint (`POST /micropub`), returning the Location URL.
    pub async fn publish_micropub(
        &self,
        content: &str,
        name: Option<&str>,
        categories: &[String],
    ) -> Result<Option<String>, IntegrationError> {
        let body_text = require_non_empty(PROVIDER, "content", content)?;
        let mut params = vec![("h", "entry".to_string()), ("content", body_text)];
        if let Some(title) = name.filter(|s| !s.trim().is_empty()) {
            params.push(("name", title.to_string()));
        }
        for cat in categories {
            if !cat.trim().is_empty() {
                params.push(("category[]", cat.clone()));
            }
        }
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/micropub", self.origin))
            .with_bearer_auth(&self.access_token)
            .with_form_body(&params);
        let resp = self.send_checked(req).await?;
        Ok(resp.header("location").map(ToString::to_string))
    }

    pub async fn delete_micropub(&self, post_url: &str) -> Result<(), IntegrationError> {
        let url = require_non_empty(PROVIDER, "post_url", post_url)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/micropub", self.origin))
            .with_bearer_auth(&self.access_token)
            .with_form_body(&[("action", "delete".to_string()), ("url", url)]);
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn get_config(&self) -> Result<serde_json::Value, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/micropub?q=config", self.origin),
        )
        .with_bearer_auth(&self.access_token);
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
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn publishes_and_deletes_via_micropub() {
        let mut hdrs = BTreeMap::new();
        hdrs.insert(
            "location".into(),
            "https://creator.micro.blog/2026/11/30/hello.html".into(),
        );
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse {
                status: 202,
                headers: hdrs,
                body: vec![],
            },
            HttpResponse {
                status: 204,
                headers: BTreeMap::new(),
                body: vec![],
            },
        ]));
        let client = MicroBlogClient::new("mb-tok", mock).unwrap();
        let loc = client
            .publish_micropub("Hello Fediverse", Some("Greeting"), &["art".into()])
            .await
            .unwrap();
        assert_eq!(
            loc.as_deref(),
            Some("https://creator.micro.blog/2026/11/30/hello.html")
        );
        client
            .delete_micropub("https://creator.micro.blog/2026/11/30/hello.html")
            .await
            .unwrap();
    }
}
