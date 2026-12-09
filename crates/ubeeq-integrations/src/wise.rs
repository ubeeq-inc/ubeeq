use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "wise";
const WISE_LIVE_ORIGIN: &str = "https://api.wise.com";
const WISE_SANDBOX_ORIGIN: &str = "https://api.sandbox.transferwise.tech";

pub const WISE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WiseProfile {
    pub id: u64,
    #[serde(rename = "type")]
    pub profile_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WiseTransfer {
    pub id: u64,
    pub status: String,
    #[serde(rename = "customerTransactionId")]
    pub customer_transaction_id: Option<String>,
}

#[derive(Clone)]
pub struct WiseClient {
    api_origin: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl WiseClient {
    pub fn new(
        api_token: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: if sandbox {
                WISE_SANDBOX_ORIGIN.to_string()
            } else {
                WISE_LIVE_ORIGIN.to_string()
            },
            api_token: tok,
            transport,
        })
    }

    pub async fn list_profiles(&self) -> Result<Vec<WiseProfile>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/v2/profiles", self.api_origin))
            .with_bearer_auth(&self.api_token);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_transfer(
        &self,
        target_account: u64,
        quote_uuid: &str,
        customer_transaction_id: &str,
        reference: Option<&str>,
    ) -> Result<WiseTransfer, IntegrationError> {
        let q = require_non_empty(PROVIDER, "quote_uuid", quote_uuid)?;
        let tx = require_non_empty(PROVIDER, "customer_transaction_id", customer_transaction_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/v1/transfers", self.api_origin),
        )
        .with_bearer_auth(&self.api_token)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({
                "targetAccount": target_account,
                "quoteUuid": q,
                "customerTransactionId": tx,
                "details": { "reference": reference.unwrap_or("Creator payout") }
            }),
        )?;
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
    async fn lists_profiles_and_creates_idempotent_transfer() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!([{ "id": 100, "type": "business" }])),
            HttpResponse::json_ok(
                json!({ "id": 500, "status": "incoming_payment_waiting", "customerTransactionId": "tx-uuid-1" }),
            ),
        ]));
        let client = WiseClient::new("wise-tok", true, mock).unwrap();
        assert_eq!(client.list_profiles().await.unwrap()[0].id, 100);
        let tr = client
            .create_transfer(200, "quote-1", "tx-uuid-1", Some("Payout"))
            .await
            .unwrap();
        assert_eq!(tr.id, 500);
    }
}
