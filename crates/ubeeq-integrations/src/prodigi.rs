use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "prodigi";
const PRODIGI_LIVE_ORIGIN: &str = "https://api.prodigi.com/v4.0";
const PRODIGI_SANDBOX_ORIGIN: &str = "https://api.sandbox.prodigi.com/v4.0";

pub const PRODIGI_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Deserialize)]
struct ProdigiOrderEnvelope {
    order: ProdigiOrder,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProdigiOrder {
    pub id: String,
    #[serde(rename = "merchantReference")]
    pub merchant_reference: Option<String>,
    pub status: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct ProdigiClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl ProdigiClient {
    pub fn new(
        api_key: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: if sandbox {
                PRODIGI_SANDBOX_ORIGIN.to_string()
            } else {
                PRODIGI_LIVE_ORIGIN.to_string()
            },
            api_key: key,
            transport,
        })
    }

    pub async fn create_order(
        &self,
        payload: &serde_json::Value,
        idempotency_key: &str,
    ) -> Result<ProdigiOrder, IntegrationError> {
        let idem = require_non_empty(PROVIDER, "idempotency_key", idempotency_key)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/Orders", self.api_origin))
            .with_header("x-api-key", self.api_key.clone())
            .with_header("idempotency-key", idem)
            .with_json_body(PROVIDER, payload)?;
        let env: ProdigiOrderEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.order)
    }

    pub async fn get_order(&self, order_id: &str) -> Result<ProdigiOrder, IntegrationError> {
        let id = require_non_empty(PROVIDER, "order_id", order_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/Orders/{id}", self.api_origin))
            .with_header("x-api-key", self.api_key.clone());
        let env: ProdigiOrderEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.order)
    }

    pub async fn cancel_order(
        &self,
        order_id: &str,
    ) -> Result<serde_json::Value, IntegrationError> {
        let id = require_non_empty(PROVIDER, "order_id", order_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/Orders/{id}/actions/cancel", self.api_origin),
        )
        .with_header("x-api-key", self.api_key.clone());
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
    async fn creates_and_fetches_fine_art_print_order() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "order": { "id": "ord_1", "merchantReference": "ref-1" } }),
            ),
            HttpResponse::json_ok(
                json!({ "order": { "id": "ord_1", "merchantReference": "ref-1" } }),
            ),
        ]));
        let client = ProdigiClient::new("prodigi-key", true, mock.clone()).unwrap();
        let created = client
            .create_order(&json!({ "merchantReference": "ref-1" }), "idem-p1")
            .await
            .unwrap();
        assert_eq!(created.id, "ord_1");
        assert!(
            mock.recorded_requests()[0]
                .url
                .contains("sandbox.prodigi.com")
        );
        assert_eq!(client.get_order("ord_1").await.unwrap().id, "ord_1");
    }
}
