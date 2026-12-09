use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "webflow";
const WEBFLOW_API_ORIGIN: &str = "https://api.webflow.com/v2";

pub const WEBFLOW_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct WebflowSitesEnvelope {
    sites: Vec<WebflowSite>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebflowSite {
    pub id: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
    #[serde(rename = "shortName")]
    pub short_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebflowCmsItem {
    pub id: String,
    #[serde(rename = "isDraft", default)]
    pub is_draft: bool,
    #[serde(rename = "fieldData")]
    pub field_data: serde_json::Value,
}

/// Verifies Webflow `x-webflow-signature` (`HMAC-SHA256(timestamp:body)`) in constant time.
pub fn verify_webflow_webhook_signature(
    webhook_secret: &str,
    timestamp_header: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in x-webflow-signature",
        )
    })?;
    let mut msg = format!("{}:", timestamp_header.trim()).into_bytes();
    msg.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &msg);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Webflow webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct WebflowClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl WebflowClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: WEBFLOW_API_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_sites(&self) -> Result<Vec<WebflowSite>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/sites", self.api_origin))
            .with_bearer_auth(&self.access_token);
        let env: WebflowSitesEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.sites)
    }

    pub async fn create_cms_item(
        &self,
        collection_id: &str,
        field_data: serde_json::Value,
        is_draft: bool,
    ) -> Result<WebflowCmsItem, IntegrationError> {
        let cid = require_non_empty(PROVIDER, "collection_id", collection_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/collections/{cid}/items", self.api_origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({ "isDraft": is_draft, "fieldData": field_data }),
        )?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_cms_item(
        &self,
        collection_id: &str,
        item_id: &str,
    ) -> Result<(), IntegrationError> {
        let cid = require_non_empty(PROVIDER, "collection_id", collection_id)?;
        let iid = require_non_empty(PROVIDER, "item_id", item_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/collections/{cid}/items/{iid}", self.api_origin),
        )
        .with_bearer_auth(&self.access_token);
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
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn lists_sites_creates_item_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({ "sites": [{ "id": "s1", "displayName": "Portfolio" }] })),
            HttpResponse::json_ok(
                json!({ "id": "it1", "isDraft": false, "fieldData": { "name": "Work 1" } }),
            ),
        ]));
        let client = WebflowClient::new("wf-tok", mock).unwrap();
        assert_eq!(client.list_sites().await.unwrap()[0].id, "s1");
        let item = client
            .create_cms_item("col1", json!({ "name": "Work 1" }), false)
            .await
            .unwrap();
        assert_eq!(item.id, "it1");

        let body = br#"{"triggerType":"collection_item_created"}"#;
        let mut msg = b"1700000000:".to_vec();
        msg.extend_from_slice(body);
        let sig = hex_encode(&hmac_sha256(b"wf-sec", &msg));
        assert!(verify_webflow_webhook_signature("wf-sec", "1700000000", &sig, body).is_ok());
        assert!(verify_webflow_webhook_signature("bad", "1700000000", &sig, body).is_err());
    }
}
