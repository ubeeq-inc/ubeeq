use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "inkbunny";
const INKBUNNY_API_ORIGIN: &str = "https://inkbunny.net";

pub const INKBUNNY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::SourceMigration,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InkbunnyLoginResponse {
    pub sid: String,
    pub user_id: Option<String>,
    pub ratingsmask: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct InkbunnySubmissionsEnvelope {
    #[serde(default)]
    submissions: Vec<InkbunnySubmission>,
    error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InkbunnySubmission {
    pub submission_id: String,
    pub title: String,
    pub rating_id: Option<String>,
    pub file_url_full: Option<String>,
}

#[derive(Clone)]
pub struct InkbunnyClient {
    api_origin: String,
    sid: String,
    transport: Arc<dyn HttpTransport>,
}

impl InkbunnyClient {
    pub fn new(sid: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let session_id = require_non_empty(PROVIDER, "sid", sid)?;
        Ok(Self {
            api_origin: INKBUNNY_API_ORIGIN.to_string(),
            sid: session_id,
            transport,
        })
    }

    pub async fn search_user_submissions(
        &self,
        username: &str,
        page: u32,
        submissions_per_page: u8,
    ) -> Result<Vec<InkbunnySubmission>, IntegrationError> {
        let user = require_non_empty(PROVIDER, "username", username)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api_search.php", self.api_origin),
        )
        .with_form_body(&[
            ("sid", self.sid.clone()),
            ("username", user),
            ("page", page.max(1).to_string()),
            (
                "submissions_per_page",
                submissions_per_page.clamp(1, 100).to_string(),
            ),
        ]);
        let env: InkbunnySubmissionsEnvelope =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        if let Some(err) = env.error_message {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                err,
            ));
        }
        Ok(env.submissions)
    }

    pub async fn logout(&self) -> Result<(), IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api_logout.php", self.api_origin),
        )
        .with_form_body(&[("sid", self.sid.clone())]);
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
    async fn searches_submissions_and_logs_out() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "submissions": [{ "submission_id": "333", "title": "Character Sheet", "rating_id": "0" }]
            })),
            HttpResponse::json_ok(json!({ "logout": "ok" })),
        ]));
        let client = InkbunnyClient::new("sid-123", mock).unwrap();
        let subs = client
            .search_user_submissions("artist", 1, 20)
            .await
            .unwrap();
        assert_eq!(subs[0].submission_id, "333");
        client.logout().await.unwrap();
    }
}
