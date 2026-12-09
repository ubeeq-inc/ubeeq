use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mailchimp";

pub const MAILCHIMP_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Deserialize)]
struct MailchimpListsEnvelope {
    lists: Vec<MailchimpAudience>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailchimpAudience {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MailchimpMember {
    pub id: String,
    pub email_address: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddMailchimpMemberRequest {
    pub email_address: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_fields: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct MailchimpClient {
    api_origin: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl MailchimpClient {
    /// Creates a Mailchimp Marketing API v3.0 client using `<key>-<dc>` API key format.
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let dc = key
            .rsplit_once('-')
            .map(|(_, d)| d)
            .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric()))
            .ok_or_else(|| {
                IntegrationError::new(
                    PROVIDER,
                    IntegrationErrorKind::Validation,
                    None,
                    "mailchimp api_key must include valid datacenter suffix (e.g. -us19)",
                )
            })?;
        let auth = format!("Basic {}", BASE64.encode(format!("anystring:{key}")));
        Ok(Self {
            api_origin: format!("https://{dc}.api.mailchimp.com/3.0"),
            auth_header: auth,
            transport,
        })
    }

    pub async fn list_audiences(&self) -> Result<Vec<MailchimpAudience>, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/lists", self.api_origin))
            .with_header("authorization", self.auth_header.clone());
        let env: MailchimpListsEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.lists)
    }

    pub async fn add_member(
        &self,
        list_id: &str,
        payload: &AddMailchimpMemberRequest,
    ) -> Result<MailchimpMember, IntegrationError> {
        let lid = require_non_empty(PROVIDER, "list_id", list_id)?;
        require_non_empty(PROVIDER, "email_address", &payload.email_address)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/lists/{lid}/members", self.api_origin),
        )
        .with_header("authorization", self.auth_header.clone())
        .with_json_body(PROVIDER, payload)?;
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
    async fn validates_datacenter_and_adds_member() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": "mem1", "email_address": "fan@example.com", "status": "subscribed"
        }))]));
        assert!(MailchimpClient::new("invalidkey", mock.clone()).is_err());
        let client = MailchimpClient::new("secretkey-us21", mock.clone()).unwrap();
        let mem = client
            .add_member(
                "aud-1",
                &AddMailchimpMemberRequest {
                    email_address: "fan@example.com".into(),
                    status: "subscribed".into(),
                    merge_fields: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(mem.id, "mem1");
        assert!(
            mock.recorded_requests()[0]
                .url
                .starts_with("https://us21.api.mailchimp.com/3.0/")
        );
    }
}
