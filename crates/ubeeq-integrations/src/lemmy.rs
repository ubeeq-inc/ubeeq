use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "lemmy";

pub const LEMMY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct LemmyPostEnvelope {
    post_view: LemmyPostView,
}

#[derive(Debug, Clone, Deserialize)]
struct LemmyPostView {
    post: LemmyPost,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LemmyPost {
    pub id: u64,
    pub name: String,
    pub ap_id: Option<String>,
    #[serde(default)]
    pub nsfw: bool,
}

#[derive(Clone)]
pub struct LemmyClient {
    origin: String,
    jwt: String,
    transport: Arc<dyn HttpTransport>,
}

impl LemmyClient {
    pub fn new(
        instance_url: &str,
        jwt: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        let token = require_non_empty(PROVIDER, "jwt", jwt)?;
        Ok(Self {
            origin,
            jwt: token,
            transport,
        })
    }

    pub async fn create_post(
        &self,
        community_id: u64,
        name: &str,
        url: Option<&str>,
        body: Option<&str>,
        nsfw: bool,
    ) -> Result<LemmyPost, IntegrationError> {
        let title = require_non_empty(PROVIDER, "name", name)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/api/v3/post", self.origin))
            .with_bearer_auth(&self.jwt)
            .with_json_body(
                PROVIDER,
                &serde_json::json!({
                    "community_id": community_id,
                    "name": title,
                    "url": url,
                    "body": body,
                    "nsfw": nsfw
                }),
            )?;
        let env: LemmyPostEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.post_view.post)
    }

    pub async fn delete_post(&self, post_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/v3/post/delete", self.origin),
        )
        .with_bearer_auth(&self.jwt)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({ "post_id": post_id, "deleted": true }),
        )?;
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
    async fn creates_and_deletes_post() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "post_view": { "post": { "id": 77, "name": "New Release", "nsfw": false } } }),
            ),
            HttpResponse::json_ok(
                json!({ "post_view": { "post": { "id": 77, "name": "New Release", "nsfw": false } } }),
            ),
        ]));
        let client = LemmyClient::new("https://lemmy.world", "jwt-tok", mock).unwrap();
        let post = client
            .create_post(
                5,
                "New Release",
                Some("https://creator.example"),
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(post.id, 77);
        client.delete_post(77).await.unwrap();
    }
}
