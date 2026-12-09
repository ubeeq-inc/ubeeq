use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hmac_sha256, parse_retry_after_seconds, require_non_empty,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "resend";
const RESEND_API_ORIGIN: &str = "https://api.resend.com";

pub const RESEND_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize)]
pub struct SendResendEmailRequest {
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResendEmailId {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ResendBatchResponse {
    data: Vec<ResendEmailId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResendEmailRecord {
    pub id: String,
    pub from: String,
    pub to: Vec<String>,
    pub subject: String,
    pub last_event: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResendDomainStatus {
    pub id: String,
    pub name: String,
    pub status: String,
}

/// Verifies Svix/Resend webhook signatures (`svix-id`, `svix-timestamp`, `svix-signature`)
/// in constant time with replay-window enforcement.
pub fn verify_resend_webhook_signature(
    webhook_secret: &str,
    svix_id: &str,
    svix_timestamp: &str,
    svix_signature: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret_str = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let raw_secret = secret_str.strip_prefix("whsec_").unwrap_or(&secret_str);
    let secret_bytes = BASE64.decode(raw_secret).map_err(|_| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid base64 webhook secret",
        )
    })?;
    let ts: i64 = svix_timestamp.trim().parse().map_err(|_| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid svix-timestamp",
        )
    })?;
    if (now_unix_seconds - ts).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "svix-timestamp outside replay tolerance window",
        ));
    }

    let mut signed = format!("{}.{}.", svix_id.trim(), ts).into_bytes();
    signed.extend_from_slice(raw_body);
    let expected = hmac_sha256(&secret_bytes, &signed);

    let matched = svix_signature.split_whitespace().any(|entry| {
        let Some((ver, sig_b64)) = entry.split_once(',') else {
            return false;
        };
        if ver != "v1" {
            return false;
        }
        BASE64
            .decode(sig_b64)
            .map(|decoded| constant_time_eq(&expected, &decoded))
            .unwrap_or(false)
    });

    if matched {
        Ok(())
    } else {
        Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "resend webhook signature mismatch",
        ))
    }
}

#[derive(Clone)]
pub struct ResendClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl ResendClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: RESEND_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    pub async fn send_email(
        &self,
        payload: &SendResendEmailRequest,
        idempotency_key: Option<&str>,
    ) -> Result<ResendEmailId, IntegrationError> {
        require_non_empty(PROVIDER, "from", &payload.from)?;
        if payload.to.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "at least one recipient is required",
            ));
        }
        let mut req = HttpRequest::new(HttpMethod::Post, format!("{}/emails", self.api_origin))
            .with_bearer_auth(&self.api_key)
            .with_json_body(PROVIDER, payload)?;
        if let Some(key) = idempotency_key.filter(|k| !k.trim().is_empty()) {
            req = req.with_header("idempotency-key", key);
        }
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn send_batch(
        &self,
        payloads: &[SendResendEmailRequest],
        idempotency_key: Option<&str>,
    ) -> Result<Vec<ResendEmailId>, IntegrationError> {
        if payloads.is_empty() {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "batch must not be empty",
            ));
        }
        let mut req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/emails/batch", self.api_origin),
        )
        .with_bearer_auth(&self.api_key)
        .with_json_body(PROVIDER, &payloads)?;
        if let Some(key) = idempotency_key.filter(|k| !k.trim().is_empty()) {
            req = req.with_header("idempotency-key", key);
        }
        let batch: ResendBatchResponse = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(batch.data)
    }

    pub async fn get_email(&self, email_id: &str) -> Result<ResendEmailRecord, IntegrationError> {
        let id = require_non_empty(PROVIDER, "email_id", email_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/emails/{id}", self.api_origin))
            .with_bearer_auth(&self.api_key);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_domain(
        &self,
        domain_id: &str,
    ) -> Result<ResendDomainStatus, IntegrationError> {
        let id = require_non_empty(PROVIDER, "domain_id", domain_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/domains/{id}", self.api_origin))
            .with_bearer_auth(&self.api_key);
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
    async fn sends_email_with_idempotency_and_verifies_svix_signature() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": "em_123"
        }))]));
        let client = ResendClient::new("re_test_key", mock.clone()).unwrap();
        let sent = client
            .send_email(
                &SendResendEmailRequest {
                    from: "receipts@example.com".into(),
                    to: vec!["buyer@example.com".into()],
                    subject: "Receipt".into(),
                    html: Some("<p>Thanks!</p>".into()),
                    text: None,
                    reply_to: None,
                },
                Some("idem-email-1"),
            )
            .await
            .unwrap();
        assert_eq!(sent.id, "em_123");
        assert_eq!(
            mock.recorded_requests()[0]
                .headers
                .get("idempotency-key")
                .map(String::as_str),
            Some("idem-email-1")
        );

        let raw_secret = b"super-secret-bytes-1234";
        let whsec = format!("whsec_{}", BASE64.encode(raw_secret));
        let body = br#"{"type":"email.delivered"}"#;
        let ts = 1_700_000_000i64;
        let mut to_sign = format!("msg_1.{ts}.").into_bytes();
        to_sign.extend_from_slice(body);
        let sig = format!("v1,{}", BASE64.encode(hmac_sha256(raw_secret, &to_sign)));
        assert!(
            verify_resend_webhook_signature(
                &whsec,
                "msg_1",
                &ts.to_string(),
                &sig,
                body,
                ts + 5,
                300
            )
            .is_ok()
        );
        assert!(
            verify_resend_webhook_signature(
                &whsec,
                "msg_1",
                &ts.to_string(),
                &sig,
                body,
                ts + 999,
                300
            )
            .is_err()
        );
    }
}
