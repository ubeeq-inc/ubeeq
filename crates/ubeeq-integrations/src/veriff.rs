use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "veriff";
const VERIFF_API_ORIGIN: &str = "https://stationapi.veriff.com/v1";

pub const VERIFF_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Deserialize)]
struct VeriffSessionEnvelope {
    verification: VeriffSession,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VeriffSession {
    pub id: String,
    pub url: Option<String>,
    pub status: Option<String>,
}

/// Verifies Veriff `X-HMAC-SIGNATURE` (hex HMAC-SHA256) in constant time.
pub fn verify_veriff_webhook_signature(
    shared_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "shared_secret", shared_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-HMAC-SIGNATURE",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Veriff webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct VeriffClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl VeriffClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: VERIFF_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn create_session(
        &self,
        vendor_data: &str,
        callback: Option<&str>,
    ) -> Result<VeriffSession, IntegrationError> {
        let vd = require_non_empty(PROVIDER, "vendor_data", vendor_data)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/sessions", self.api_origin))
            .with_header("x-auth-client", self.api_key.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({
                    "verification": { "vendorData": vd, "callback": callback }
                }),
            )?;
        let env: VeriffSessionEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.verification)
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
    async fn creates_session_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "verification": { "id": "vf-1", "url": "https://magic.veriff.me/v/1", "status": "created" }
        }))]));
        let client = VeriffClient::new("vf-key", mock).unwrap();
        assert_eq!(
            client.create_session("creator-9", None).await.unwrap().id,
            "vf-1"
        );

        let body = br#"{"status":"success"}"#;
        let sig = hex_encode(&hmac_sha256(b"vf-sec", body));
        assert!(verify_veriff_webhook_signature("vf-sec", &sig, body).is_ok());
        assert!(verify_veriff_webhook_signature("bad", &sig, body).is_err());
    }
}
