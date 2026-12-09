use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "eventbrite";
const EB_API_ORIGIN: &str = "https://www.eventbriteapi.com/v3";

pub const EVENTBRITE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct EbEventsEnvelope {
    events: Vec<EventbriteEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventbriteEvent {
    pub id: String,
    pub status: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone)]
pub struct EventbriteClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl EventbriteClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: EB_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_organization_events(
        &self,
        organization_id: &str,
    ) -> Result<Vec<EventbriteEvent>, IntegrationError> {
        let oid = require_non_empty(PROVIDER, "organization_id", organization_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/organizations/{oid}/events/", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
        let env: EbEventsEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.events)
    }

    pub async fn get_event(&self, event_id: &str) -> Result<EventbriteEvent, IntegrationError> {
        let id = require_non_empty(PROVIDER, "event_id", event_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/events/{id}/", self.api_origin))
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
    async fn lists_organization_events() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "events": [{ "id": "ev1", "status": "live", "url": "https://eventbrite.com/e/1" }]
        }))]));
        let client = EventbriteClient::new("eb-tok", mock).unwrap();
        assert_eq!(
            client.list_organization_events("org1").await.unwrap()[0].id,
            "ev1"
        );
    }
}
