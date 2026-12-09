use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "teachable";
const TEACHABLE_API_ORIGIN: &str = "https://developers.teachable.com/v1";

pub const TEACHABLE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct TeachableCoursesEnvelope {
    courses: Vec<TeachableCourse>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TeachableCourse {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub is_published: bool,
}

#[derive(Clone)]
pub struct TeachableClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl TeachableClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: TEACHABLE_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn list_courses(&self) -> Result<Vec<TeachableCourse>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/courses", self.api_origin))
            .with_header("apikey", self.api_key.clone());
        let env: TeachableCoursesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.courses)
    }

    pub async fn enroll_user(&self, user_id: u64, course_id: u64) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/enroll", self.api_origin))
            .with_header("apikey", self.api_key.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "user_id": user_id, "course_id": course_id }),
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
    async fn lists_courses_and_enrolls_student() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "courses": [{ "id": 10, "name": "Color Theory", "is_published": true }] }),
            ),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = TeachableClient::new("tch-key", mock).unwrap();
        assert_eq!(client.list_courses().await.unwrap()[0].id, 10);
        client.enroll_user(99, 10).await.unwrap();
    }
}
