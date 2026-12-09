use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "circle";
const CIRCLE_API_ORIGIN: &str = "https://app.circle.so/api/admin/v2";

pub const CIRCLE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
pub struct CircleMember {
    pub id: u64,
    pub email: String,
    pub name: Option<String>,
}

#[derive(Clone)]
pub struct CircleClient {
    api_origin: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl CircleClient {
    pub fn new(
        api_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: CIRCLE_API_ORIGIN.to_string(),
            api_token: tok,
            transport,
        })
    }

    pub async fn invite_member(
        &self,
        email: &str,
        name: Option<&str>,
        space_ids: &[u64],
    ) -> Result<CircleMember, IntegrationError> {
        let em = require_non_empty(PROVIDER, "email", email)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/community_members", self.api_origin),
        )
        .with_header("authorization", format!("Token {}", self.api_token))
        .with_json_body(
            PROVIDER,
            &serde_json::json!({ "email": em, "name": name, "space_ids": space_ids }),
        )?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn remove_member(&self, member_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/community_members/{member_id}", self.api_origin),
        )
        .with_header("authorization", format!("Token {}", self.api_token));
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
    async fn invites_and_removes_member() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": 31, "email": "m@example.com", "name": "Member" })),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = CircleClient::new("cir-tok", mock).unwrap();
        assert_eq!(
            client
                .invite_member("m@example.com", Some("Member"), &[1])
                .await
                .unwrap()
                .id,
            31
        );
        client.remove_member(31).await.unwrap();
    }
}
