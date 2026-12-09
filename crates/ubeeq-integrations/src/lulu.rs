use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "lulu";
const LULU_LIVE_ORIGIN: &str = "https://api.lulu.com";
const LULU_SANDBOX_ORIGIN: &str = "https://api.sandbox.lulu.com";

pub const LULU_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LuluPrintJob {
    pub id: u64,
    pub external_id: Option<String>,
    pub status: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct LuluClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl LuluClient {
    pub fn new(
        access_token: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: if sandbox {
                LULU_SANDBOX_ORIGIN.to_string()
            } else {
                LULU_LIVE_ORIGIN.to_string()
            },
            access_token: tok,
            transport,
        })
    }

    pub async fn create_print_job(
        &self,
        payload: &serde_json::Value,
    ) -> Result<LuluPrintJob, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/print-jobs/", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_print_job(&self, print_job_id: u64) -> Result<LuluPrintJob, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/print-jobs/{print_job_id}/", self.api_origin),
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
    use serde_json::json;

    #[tokio::test]
    async fn creates_and_fetches_book_print_job() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "id": 9001, "external_id": "book-1" })),
            HttpResponse::json_ok(json!({ "id": 9001, "external_id": "book-1" })),
        ]));
        let client = LuluClient::new("lulu-tok", true, mock).unwrap();
        let job = client
            .create_print_job(&json!({ "external_id": "book-1" }))
            .await
            .unwrap();
        assert_eq!(job.id, 9001);
        assert_eq!(client.get_print_job(9001).await.unwrap().id, 9001);
    }
}
