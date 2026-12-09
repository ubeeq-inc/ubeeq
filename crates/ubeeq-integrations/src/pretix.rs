use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "pretix";

pub const PRETIX_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct PretixResults<T> {
    results: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PretixEvent {
    pub slug: String,
    #[serde(default)]
    pub live: bool,
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PretixOrder {
    pub code: String,
    pub status: String,
    pub email: Option<String>,
    pub total: Option<String>,
}

#[derive(Clone)]
pub struct PretixClient {
    base_url: String,
    organizer_slug: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl PretixClient {
    pub fn new(
        base_url: &str,
        organizer_slug: &str,
        api_token: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let org = require_non_empty(PROVIDER, "organizer_slug", organizer_slug)?;
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            base_url: origin,
            organizer_slug: org,
            api_token: tok,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, suffix: &str) -> HttpRequest {
        HttpRequest::new(
            method,
            format!(
                "{}/api/v1/organizers/{}/{suffix}",
                self.base_url, self.organizer_slug
            ),
        )
        .with_header("authorization", format!("Token {}", self.api_token))
    }

    pub async fn list_events(&self) -> Result<Vec<PretixEvent>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "events/");
        let env: PretixResults<PretixEvent> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
    }

    pub async fn list_orders(
        &self,
        event_slug: &str,
    ) -> Result<Vec<PretixOrder>, IntegrationError> {
        let ev = require_non_empty(PROVIDER, "event_slug", event_slug)?;
        let req = self.authed(HttpMethod::Get, &format!("events/{ev}/orders/"));
        let env: PretixResults<PretixOrder> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.results)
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
    async fn lists_self_hosted_events_and_orders() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "results": [{ "slug": "expo-2026", "live": true, "currency": "USD" }] }),
            ),
            HttpResponse::json_ok(
                json!({ "results": [{ "code": "ORD1", "status": "p", "total": "25.00" }] }),
            ),
        ]));
        let client = PretixClient::new(
            "https://tickets.creator.example",
            "studio",
            "px-tok",
            false,
            mock,
        )
        .unwrap();
        assert_eq!(client.list_events().await.unwrap()[0].slug, "expo-2026");
        assert_eq!(
            client.list_orders("expo-2026").await.unwrap()[0].code,
            "ORD1"
        );
    }
}
