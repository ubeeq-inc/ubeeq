use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "writefreely";

pub const WRITEFREELY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct WriteFreelyEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteFreelyPost {
    pub id: String,
    pub slug: Option<String>,
    pub title: Option<String>,
    pub body: String,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateWriteFreelyPostRequest {
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// Client for WriteFreely and Write.as instances (arbitrary public HTTPS origin).
#[derive(Clone)]
pub struct WriteFreelyClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl WriteFreelyClient {
    pub fn new(
        instance_url: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            origin,
            access_token: token,
            transport,
        })
    }

    pub async fn publish_post(
        &self,
        collection_alias: Option<&str>,
        payload: &CreateWriteFreelyPostRequest,
    ) -> Result<WriteFreelyPost, IntegrationError> {
        require_non_empty(PROVIDER, "body", &payload.body)?;
        let url = match collection_alias.filter(|a| !a.trim().is_empty()) {
            Some(alias) => format!("{}/api/collections/{alias}/posts", self.origin),
            None => format!("{}/api/posts", self.origin),
        };
        let req = HttpRequest::new(HttpMethod::Post, url)
            .with_header("authorization", format!("Token {}", self.access_token))
            .with_json_body(PROVIDER, payload)?;
        let env: WriteFreelyEnvelope<WriteFreelyPost> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn update_post(
        &self,
        post_id: &str,
        payload: &CreateWriteFreelyPostRequest,
    ) -> Result<WriteFreelyPost, IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/posts/{id}", self.origin))
            .with_header("authorization", format!("Token {}", self.access_token))
            .with_json_body(PROVIDER, payload)?;
        let env: WriteFreelyEnvelope<WriteFreelyPost> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn delete_post(&self, post_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "post_id", post_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/api/posts/{id}", self.origin),
        )
        .with_header("authorization", format!("Token {}", self.access_token));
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
    async fn publishes_and_deletes_collection_post() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "data": { "id": "wf1", "slug": "chapter-1", "title": "Chapter 1", "body": "Once upon a time" }
            })),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = WriteFreelyClient::new("https://write.as", "wf-tok", mock).unwrap();
        let post = client
            .publish_post(
                Some("my-blog"),
                &CreateWriteFreelyPostRequest {
                    body: "Once upon a time".into(),
                    title: Some("Chapter 1".into()),
                    font: Some("serif".into()),
                    lang: Some("en".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(post.id, "wf1");
        client.delete_post("wf1").await.unwrap();
    }
}
