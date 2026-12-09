use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "porkbun";
const PORKBUN_API_ORIGIN: &str = "https://api.porkbun.com/api/json/v3";

pub const PORKBUN_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PorkbunDnsRecord {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub content: String,
}

#[derive(Clone)]
pub struct PorkbunClient {
    api_origin: String,
    api_key: String,
    secret_api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl PorkbunClient {
    pub fn new(
        api_key: &str,
        secret_api_key: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let sec = require_non_empty(PROVIDER, "secret_api_key", secret_api_key)?;
        Ok(Self {
            api_origin: PORKBUN_API_ORIGIN.to_string(),
            api_key: key,
            secret_api_key: sec,
            transport,
        })
    }

    pub async fn create_dns_record(
        &self,
        domain: &str,
        record_type: &str,
        name: &str,
        content: &str,
        ttl: u32,
    ) -> Result<String, IntegrationError> {
        let d = require_non_empty(PROVIDER, "domain", domain)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/dns/create/{d}", self.api_origin),
        )
        .with_json_body(
            PROVIDER,
            &serde_json::json!({
                "apikey": self.api_key,
                "secretapikey": self.secret_api_key,
                "type": record_type,
                "name": name,
                "content": content,
                "ttl": ttl.to_string()
            }),
        )?;
        let body: serde_json::Value = self.send_checked(req).await?.parse_json(PROVIDER)?;
        if body["status"] != "SUCCESS" {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                body["message"].as_str().unwrap_or("porkbun error"),
            ));
        }
        Ok(body["id"].to_string().trim_matches('"').to_string())
    }

    pub async fn delete_dns_record(
        &self,
        domain: &str,
        record_id: &str,
    ) -> Result<(), IntegrationError> {
        let d = require_non_empty(PROVIDER, "domain", domain)?;
        let id = require_non_empty(PROVIDER, "record_id", record_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/dns/delete/{d}/{id}", self.api_origin),
        )
        .with_json_body(
            PROVIDER,
            &serde_json::json!({
                "apikey": self.api_key,
                "secretapikey": self.secret_api_key
            }),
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
    async fn creates_and_deletes_dns_record() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "status": "SUCCESS", "id": "12345" })),
            HttpResponse::json_ok(json!({ "status": "SUCCESS" })),
        ]));
        let client = PorkbunClient::new("pk1", "sk1", mock).unwrap();
        let id = client
            .create_dns_record("creator.example", "CNAME", "www", "site.pages.dev", 600)
            .await
            .unwrap();
        assert_eq!(id, "12345");
        client
            .delete_dns_record("creator.example", "12345")
            .await
            .unwrap();
    }
}
