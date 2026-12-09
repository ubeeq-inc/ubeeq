use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "stripe";
const STRIPE_API_ORIGIN: &str = "https://api.stripe.com/v1";

pub const STRIPE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StripeCheckoutSession {
    pub id: String,
    pub url: Option<String>,
    pub status: Option<String>,
    pub payment_status: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StripePaymentIntent {
    pub id: String,
    pub amount: i64,
    pub currency: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StripeRefund {
    pub id: String,
    pub amount: i64,
    pub status: Option<String>,
    pub payment_intent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StripeAccount {
    pub id: String,
    #[serde(default)]
    pub charges_enabled: bool,
    #[serde(default)]
    pub payouts_enabled: bool,
    #[serde(default)]
    pub details_submitted: bool,
}

#[derive(Debug, Clone)]
pub struct CreateCheckoutSessionRequest {
    pub mode: String,
    pub success_url: String,
    pub cancel_url: String,
    pub price_id: String,
    pub quantity: u32,
    pub client_reference_id: Option<String>,
    pub customer_email: Option<String>,
}

/// Verifies `Stripe-Signature` (`t=<unix>,v1=<hex>`) in constant time with replay-window enforcement.
pub fn verify_stripe_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let mut timestamp: Option<i64> = None;
    let mut v1_sigs: Vec<Vec<u8>> = Vec::new();

    for part in signature_header.split(',') {
        let mut kv = part.trim().splitn(2, '=');
        let k = kv.next().unwrap_or("");
        let v = kv.next().unwrap_or("");
        match k {
            "t" => {
                timestamp = v.parse::<i64>().ok();
            }
            "v1" => {
                if let Some(decoded) = hex_decode(v) {
                    v1_sigs.push(decoded);
                }
            }
            _ => {}
        }
    }

    let ts = timestamp.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing timestamp in Stripe-Signature",
        )
    })?;
    if (now_unix_seconds - ts).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Stripe-Signature timestamp outside replay tolerance window",
        ));
    }
    if v1_sigs.is_empty() {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing v1 signature in Stripe-Signature",
        ));
    }

    let mut signed_payload = format!("{ts}.").into_bytes();
    signed_payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &signed_payload);

    if v1_sigs.iter().any(|sig| constant_time_eq(&expected, sig)) {
        Ok(())
    } else {
        Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Stripe-Signature verification failed",
        ))
    }
}

/// Mechanism-only Stripe REST client (no pricing plans, fee splits, or product policy).
#[derive(Clone)]
pub struct StripeClient {
    api_origin: String,
    secret_key: String,
    stripe_account: Option<String>,
    transport: Arc<dyn HttpTransport>,
}

impl StripeClient {
    pub fn new(
        secret_key: &str,
        stripe_account: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "secret_key", secret_key)?;
        Ok(Self {
            api_origin: STRIPE_API_ORIGIN.to_string(),
            secret_key: key,
            stripe_account: stripe_account
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            transport,
        })
    }

    fn apply_headers(&self, mut req: HttpRequest, idempotency_key: Option<&str>) -> HttpRequest {
        req = req.with_bearer_auth(&self.secret_key);
        if let Some(acct) = &self.stripe_account {
            req = req.with_header("stripe-account", acct.clone());
        }
        if let Some(key) = idempotency_key.filter(|k| !k.trim().is_empty()) {
            req = req.with_header("idempotency-key", key);
        }
        req
    }

    pub async fn create_checkout_session(
        &self,
        input: &CreateCheckoutSessionRequest,
        idempotency_key: &str,
    ) -> Result<StripeCheckoutSession, IntegrationError> {
        let idem = require_non_empty(PROVIDER, "idempotency_key", idempotency_key)?;
        let mut params = vec![
            ("mode", require_non_empty(PROVIDER, "mode", &input.mode)?),
            (
                "success_url",
                require_non_empty(PROVIDER, "success_url", &input.success_url)?,
            ),
            (
                "cancel_url",
                require_non_empty(PROVIDER, "cancel_url", &input.cancel_url)?,
            ),
            (
                "line_items[0][price]",
                require_non_empty(PROVIDER, "price_id", &input.price_id)?,
            ),
            ("line_items[0][quantity]", input.quantity.max(1).to_string()),
        ];
        if let Some(ref_id) = &input.client_reference_id {
            params.push(("client_reference_id", ref_id.clone()));
        }
        if let Some(email) = &input.customer_email {
            params.push(("customer_email", email.clone()));
        }
        let req = self
            .apply_headers(
                HttpRequest::new(
                    HttpMethod::Post,
                    format!("{}/checkout/sessions", self.api_origin),
                ),
                Some(&idem),
            )
            .with_form_body(&params);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_payment_intent(
        &self,
        payment_intent_id: &str,
    ) -> Result<StripePaymentIntent, IntegrationError> {
        let id = require_non_empty(PROVIDER, "payment_intent_id", payment_intent_id)?;
        let req = self.apply_headers(
            HttpRequest::new(
                HttpMethod::Get,
                format!("{}/payment_intents/{id}", self.api_origin),
            ),
            None,
        );
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn create_refund(
        &self,
        payment_intent_id: &str,
        amount_minor_units: Option<i64>,
        idempotency_key: &str,
    ) -> Result<StripeRefund, IntegrationError> {
        let pi = require_non_empty(PROVIDER, "payment_intent_id", payment_intent_id)?;
        let idem = require_non_empty(PROVIDER, "idempotency_key", idempotency_key)?;
        let mut params = vec![("payment_intent", pi)];
        if let Some(amt) = amount_minor_units {
            params.push(("amount", amt.to_string()));
        }
        let req = self
            .apply_headers(
                HttpRequest::new(HttpMethod::Post, format!("{}/refunds", self.api_origin)),
                Some(&idem),
            )
            .with_form_body(&params);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_connect_account(
        &self,
        account_id: &str,
    ) -> Result<StripeAccount, IntegrationError> {
        let id = require_non_empty(PROVIDER, "account_id", account_id)?;
        let req = self.apply_headers(
            HttpRequest::new(
                HttpMethod::Get,
                format!("{}/accounts/{id}", self.api_origin),
            ),
            None,
        );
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
    async fn checkout_session_uses_idempotency_key_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "id": "cs_test_123",
            "url": "https://checkout.stripe.com/c/pay/cs_test_123",
            "status": "open",
            "payment_status": "unpaid",
            "mode": "payment"
        }))]));
        let client = StripeClient::new("sk_test_fake", Some("acct_1"), mock.clone()).unwrap();
        let session = client
            .create_checkout_session(
                &CreateCheckoutSessionRequest {
                    mode: "payment".into(),
                    success_url: "https://example.com/ok".into(),
                    cancel_url: "https://example.com/cancel".into(),
                    price_id: "price_123".into(),
                    quantity: 1,
                    client_reference_id: Some("order-1".into()),
                    customer_email: None,
                },
                "idem-checkout-1",
            )
            .await
            .unwrap();
        assert_eq!(session.id, "cs_test_123");
        let req = &mock.recorded_requests()[0];
        assert_eq!(
            req.headers.get("idempotency-key").map(String::as_str),
            Some("idem-checkout-1")
        );
        assert_eq!(
            req.headers.get("stripe-account").map(String::as_str),
            Some("acct_1")
        );

        let body = br#"{"id":"evt_1","type":"checkout.session.completed"}"#;
        let ts = 1_700_000_000i64;
        let signed = format!("{ts}.{}", std::str::from_utf8(body).unwrap());
        let mac = hex_encode(&hmac_sha256(b"whsec_test", signed.as_bytes()));
        let header = format!("t={ts},v1={mac}");
        assert!(verify_stripe_webhook_signature("whsec_test", &header, body, ts + 30, 300).is_ok());
        assert!(
            verify_stripe_webhook_signature("whsec_test", &header, body, ts + 600, 300).is_err()
        );
    }
}
