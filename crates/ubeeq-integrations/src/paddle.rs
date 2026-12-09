use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "paddle";
const PADDLE_LIVE_ORIGIN: &str = "https://api.paddle.com";
const PADDLE_SANDBOX_ORIGIN: &str = "https://sandbox-api.paddle.com";

pub const PADDLE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct PaddleEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaddleTransaction {
    pub id: String,
    pub status: String,
    pub currency_code: Option<String>,
}

/// Verifies `Paddle-Signature` (`ts=<unix>;h1=<hex>`) in constant time with replay-window enforcement.
pub fn verify_paddle_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let mut ts: Option<i64> = None;
    let mut h1: Option<Vec<u8>> = None;
    for part in signature_header.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        match (kv.next().unwrap_or(""), kv.next().unwrap_or("")) {
            ("ts", v) => ts = v.parse::<i64>().ok(),
            ("h1", v) => h1 = hex_decode(v),
            _ => {}
        }
    }
    let timestamp = ts.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing ts in Paddle-Signature",
        )
    })?;
    if (now_unix_seconds - timestamp).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Paddle-Signature outside replay window",
        ));
    }
    let provided = h1.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing h1 in Paddle-Signature",
        )
    })?;
    let mut payload = format!("{timestamp}:").into_bytes();
    payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &payload);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Paddle-Signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct PaddleClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl PaddleClient {
    pub fn new(
        api_key: &str,
        sandbox: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: if sandbox {
                PADDLE_SANDBOX_ORIGIN.to_string()
            } else {
                PADDLE_LIVE_ORIGIN.to_string()
            },
            api_key: key,
            transport,
        })
    }

    pub async fn get_transaction(
        &self,
        transaction_id: &str,
    ) -> Result<PaddleTransaction, IntegrationError> {
        let id = require_non_empty(PROVIDER, "transaction_id", transaction_id)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/transactions/{id}", self.api_origin),
        )
        .with_bearer_auth(&self.api_key);
        let env: PaddleEnvelope<PaddleTransaction> =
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
    async fn fetches_transaction_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "id": "txn_1", "status": "completed", "currency_code": "USD" }
        }))]));
        let client = PaddleClient::new("pdl_key", true, mock).unwrap();
        assert_eq!(
            client.get_transaction("txn_1").await.unwrap().status,
            "completed"
        );

        let body = br#"{"event_type":"transaction.completed"}"#;
        let ts = 1_700_000_000i64;
        let mut msg = format!("{ts}:").into_bytes();
        msg.extend_from_slice(body);
        let hdr = format!("ts={ts};h1={}", hex_encode(&hmac_sha256(b"pdl-sec", &msg)));
        assert!(verify_paddle_webhook_signature("pdl-sec", &hdr, body, ts + 5, 300).is_ok());
        assert!(verify_paddle_webhook_signature("pdl-sec", &hdr, body, ts + 500, 300).is_err());
    }
}
