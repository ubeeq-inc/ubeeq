use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "notion";
const NOTION_API_ORIGIN: &str = "https://api.notion.com/v1";
const NOTION_VERSION: &str = "2022-06-28";

pub const NOTION_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NotionPage {
    pub id: String,
    pub url: Option<String>,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct NotionQueryResponse {
    results: Vec<NotionPage>,
    next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotionDatabasePage {
    pub results: Vec<NotionPage>,
    pub next_cursor: Option<String>,
}

/// Verifies Notion `X-Notion-Signature` (`sha256=<hex>`) in constant time.
pub fn verify_notion_webhook_signature(
    verification_token: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "verification_token", verification_token)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::WebhookVerification,
                Some(401),
                "missing sha256= prefix in X-Notion-Signature",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Notion-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "notion webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct NotionClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl NotionClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: NOTION_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_bearer_auth(&self.access_token)
            .with_header("notion-version", NOTION_VERSION)
    }

    pub async fn query_database(
        &self,
        database_id: &str,
        start_cursor: Option<&str>,
        page_size: u8,
    ) -> Result<NotionDatabasePage, IntegrationError> {
        let id = require_non_empty(PROVIDER, "database_id", database_id)?;
        let mut payload = serde_json::json!({ "page_size": page_size.clamp(1, 100) });
        if let Some(cur) = start_cursor.filter(|c| !c.trim().is_empty()) {
            payload["start_cursor"] = serde_json::json!(cur);
        }
        let req = self
            .authed(HttpMethod::Post, &format!("databases/{id}/query"))
            .with_json_body(PROVIDER, &payload)?;
        let resp: NotionQueryResponse = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(NotionDatabasePage {
            results: resp.results,
            next_cursor: resp.next_cursor,
        })
    }

    pub async fn create_page(
        &self,
        payload: &serde_json::Value,
    ) -> Result<NotionPage, IntegrationError> {
        let req = self
            .authed(HttpMethod::Post, "pages")
            .with_json_body(PROVIDER, payload)?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn archive_page(&self, page_id: &str) -> Result<NotionPage, IntegrationError> {
        let id = require_non_empty(PROVIDER, "page_id", page_id)?;
        let req = self
            .authed(HttpMethod::Patch, &format!("pages/{id}"))
            .with_json_body(PROVIDER, &serde_json::json!({ "archived": true }))?;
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
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn queries_database_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "results": [{ "id": "pg-1", "url": "https://notion.so/pg-1", "archived": false }],
            "next_cursor": "c2"
        }))]));
        let client = NotionClient::new("secret_tok", mock).unwrap();
        let page = client.query_database("db-1", None, 25).await.unwrap();
        assert_eq!(page.results[0].id, "pg-1");
        assert_eq!(page.next_cursor.as_deref(), Some("c2"));

        let body = br#"{"type":"page.updated"}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"ntn-sec", body)));
        assert!(verify_notion_webhook_signature("ntn-sec", &sig, body).is_ok());
        assert!(verify_notion_webhook_signature("bad", &sig, body).is_err());
    }
}
