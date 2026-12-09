use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "btcpay";

pub const BTCPAY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BtcPayInvoice {
    pub id: String,
    pub status: String,
    #[serde(rename = "checkoutLink")]
    pub checkout_link: Option<String>,
}

/// Verifies BTCPay Server `BTCPay-Sig` (`sha256=<hex>`) in constant time.
pub fn verify_btcpay_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::WebhookVerification,
                Some(401),
                "missing sha256= prefix in BTCPay-Sig",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in BTCPay-Sig",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "BTCPay webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct BtcPayClient {
    base_url: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl BtcPayClient {
    pub fn new(
        base_url: &str,
        api_key: &str,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_self_hosted_origin(PROVIDER, base_url, allow_insecure_http)?;
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            base_url: origin,
            api_key: key,
            transport,
        })
    }

    pub async fn create_invoice(
        &self,
        store_id: &str,
        amount: &str,
        currency: &str,
        order_id: Option<&str>,
    ) -> Result<BtcPayInvoice, IntegrationError> {
        let sid = require_non_empty(PROVIDER, "store_id", store_id)?;
        let amt = require_non_empty(PROVIDER, "amount", amount)?;
        let curr = require_non_empty(PROVIDER, "currency", currency)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/v1/stores/{sid}/invoices", self.base_url),
        )
        .with_header("authorization", format!("token {}", self.api_key))
        .with_json_body(
            PROVIDER,
            &serde_json::json!({
                "amount": amt,
                "currency": curr,
                "metadata": { "orderId": order_id }
            }),
        )?;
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
    async fn creates_invoice_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": "inv_1", "status": "New", "checkoutLink": "https://pay.creator.example/i/inv_1"
        }))]));
        let client =
            BtcPayClient::new("https://pay.creator.example", "btc-key", false, mock).unwrap();
        assert_eq!(
            client
                .create_invoice("st1", "10.00", "USD", Some("o1"))
                .await
                .unwrap()
                .id,
            "inv_1"
        );

        let body = br#"{"type":"InvoiceSettled"}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"btc-sec", body)));
        assert!(verify_btcpay_webhook_signature("btc-sec", &sig, body).is_ok());
        assert!(verify_btcpay_webhook_signature("bad", &sig, body).is_err());
    }
}
