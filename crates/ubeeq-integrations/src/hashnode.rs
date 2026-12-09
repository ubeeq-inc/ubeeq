use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "hashnode";
const HASHNODE_GQL_ORIGIN: &str = "https://gql.hashnode.com";

pub const HASHNODE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HashnodePost {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub url: Option<String>,
}

#[derive(Clone)]
pub struct HashnodeClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl HashnodeClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: HASHNODE_GQL_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn publish_post(
        &self,
        publication_id: &str,
        title: &str,
        content_markdown: &str,
        slug: Option<&str>,
    ) -> Result<HashnodePost, IntegrationError> {
        let pub_id = require_non_empty(PROVIDER, "publication_id", publication_id)?;
        let title_v = require_non_empty(PROVIDER, "title", title)?;
        let md = require_non_empty(PROVIDER, "content_markdown", content_markdown)?;
        let query = "mutation PublishPost($input: PublishPostInput!) { publishPost(input: $input) { post { id slug title url } } }";
        let mut input = serde_json::json!({
            "publicationId": pub_id,
            "title": title_v,
            "contentMarkdown": md,
        });
        if let Some(s) = slug.filter(|v| !v.trim().is_empty()) {
            input["slug"] = serde_json::json!(s);
        }
        let data = self
            .graphql(query, serde_json::json!({ "input": input }))
            .await?;
        let post_val = data.pointer("/publishPost/post").cloned().ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                "hashnode publishPost missing post payload",
            )
        })?;
        serde_json::from_value(post_val).map_err(|e| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                format!("invalid hashnode post payload: {e}"),
            )
        })
    }

    pub async fn remove_post(&self, post_id: &str) -> Result<String, IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let query = "mutation RemovePost($input: RemovePostInput!) { removePost(input: $input) { post { id } } }";
        let data = self
            .graphql(query, serde_json::json!({ "input": { "id": id } }))
            .await?;
        data.pointer("/removePost/post/id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| {
                IntegrationError::new(
                    PROVIDER,
                    IntegrationErrorKind::Permanent,
                    Some(200),
                    "hashnode removePost missing id",
                )
            })
    }

    pub async fn graphql(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Post, self.api_origin.clone())
            .with_header("authorization", self.access_token.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "query": query, "variables": variables }),
            )?;
        let resp: HttpResponse = self.transport.send(req).await?;
        if !(200..300).contains(&resp.status) {
            return Err(IntegrationError::from_http_status(
                PROVIDER,
                resp.status,
                parse_retry_after_seconds(&resp.headers),
                resp.text(),
            ));
        }
        let body: serde_json::Value = resp.parse_json(PROVIDER)?;
        if let Some(errs) = body.get("errors").and_then(|e| e.as_array())
            && !errs.is_empty()
        {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                errs[0]
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("hashnode GraphQL error"),
            ));
        }
        body.get("data").cloned().ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "hashnode GraphQL response missing data",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn publishes_and_removes_post_via_graphql() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "data": { "publishPost": { "post": { "id": "hn1", "slug": "rust-post", "title": "Rust Post", "url": "https://blog.example/rust-post" } } }
            })),
            HttpResponse::json_ok(json!({
                "data": { "removePost": { "post": { "id": "hn1" } } }
            })),
        ]));
        let client = HashnodeClient::new("hn-token", mock).unwrap();
        let post = client
            .publish_post("pub-1", "Rust Post", "# Hello", Some("rust-post"))
            .await
            .unwrap();
        assert_eq!(post.id, "hn1");
        assert_eq!(client.remove_post("hn1").await.unwrap(), "hn1");
    }
}
