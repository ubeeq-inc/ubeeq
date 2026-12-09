use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "persona";
const PERSONA_API_ORIGIN: &str = "https://withpersona.com/api/v1";

pub const PERSONA_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct PersonaEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonaInquiry {
    pub id: String,
    pub attributes: serde_json::Value,
}

/// Verifies `Persona-Signature` (`t=<unix>,v1=<hex>`) in constant time with replay-window enforcement.
pub fn verify_persona_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let mut ts: Option<i64> = None;
    let mut v1s: Vec<Vec<u8>> = Vec::new();
    for entry in signature_header.split_whitespace() {
        for part in entry.split(',') {
            let mut kv = part.trim().splitn(2, '=');
            match (kv.next().unwrap_or(""), kv.next().unwrap_or("")) {
                ("t", v) => ts = v.parse::<i64>().ok(),
                ("v1", v) => {
                    if let Some(b) = hex_decode(v) {
                        v1s.push(b);
                    }
                }
                _ => {}
            }
        }
    }
    let timestamp = ts.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing timestamp in Persona-Signature",
        )
    })?;
    if (now_unix_seconds - timestamp).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Persona-Signature outside replay window",
        ));
    }
    let mut payload = format!("{timestamp}.").into_bytes();
    payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &payload);
    if v1s.iter().any(|s| constant_time_eq(&expected, s)) {
        Ok(())
    } else {
        Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Persona-Signature mismatch",
        ))
    }
}

#[derive(Clone)]
pub struct PersonaClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl PersonaClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: PERSONA_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn create_inquiry(
        &self,
        inquiry_template_id: &str,
        reference_id: &str,
    ) -> Result<PersonaInquiry, IntegrationError> {
        let tmpl = require_non_empty(PROVIDER, "inquiry_template_id", inquiry_template_id)?;
        let ref_id = require_non_empty(PROVIDER, "reference_id", reference_id)?;
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/inquiries", self.api_origin))
            .with_bearer_auth(&self.api_key)
            .with_header("persona-version", "2023-01-05")
            .with_json_body(
                PROVIDER,
                &serde_json::json!({
                    "data": {
                        "attributes": {
                            "inquiry-template-id": tmpl,
                            "reference-id": ref_id
                        }
                    }
                }),
            )?;
        let env: PersonaEnvelope<PersonaInquiry> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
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
    async fn creates_inquiry_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "id": "inq_1", "attributes": { "status": "created" } }
        }))]));
        let client = PersonaClient::new("persona_key", mock).unwrap();
        assert_eq!(
            client
                .create_inquiry("itmpl_1", "creator-1")
                .await
                .unwrap()
                .id,
            "inq_1"
        );

        let body = br#"{"data":{"type":"event"}}"#;
        let ts = 1_700_000_000i64;
        let mut msg = format!("{ts}.").into_bytes();
        msg.extend_from_slice(body);
        let hdr = format!("t={ts},v1={}", hex_encode(&hmac_sha256(b"ps-sec", &msg)));
        assert!(verify_persona_webhook_signature("ps-sec", &hdr, body, ts + 5, 300).is_ok());
        assert!(verify_persona_webhook_signature("ps-sec", &hdr, body, ts + 500, 300).is_err());
    }
}
