use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "buy_me_a_coffee";
const BMAC_API_ORIGIN: &str = "https://developers.buymeacoffee.com/api/v1";

pub const BUY_ME_A_COFFEE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::WebhookReceive,
        IntegrationCapability::Reconcile,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct BmacPage<T> {
    #[serde(default = "Vec::new")]
    data: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BmacSupporter {
    pub support_id: u64,
    pub supporter_name: Option<String>,
    pub payer_email: Option<String>,
    pub support_coffees: Option<u32>,
    pub support_currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BmacSubscription {
    pub subscription_id: u64,
    pub subscription_status: Option<String>,
    pub payer_email: Option<String>,
    pub subscription_currency: Option<String>,
}

/// Verifies `X-Signature-Sha256` (hex HMAC-SHA256) in constant time.
pub fn verify_bmac_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Signature-Sha256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Buy Me a Coffee webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct BuyMeACoffeeClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl BuyMeACoffeeClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: BMAC_API_ORIGIN.to_string(),
            access_token: token,
            transport,
        })
    }

    pub async fn list_supporters(&self, page: u32) -> Result<Vec<BmacSupporter>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{}/supporters?page={}", self.api_origin, page.max(1)),
        )
        .with_bearer_auth(&self.access_token);
        let env: BmacPage<BmacSupporter> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn list_subscriptions(
        &self,
        status: Option<&str>,
        page: u32,
    ) -> Result<Vec<BmacSubscription>, IntegrationError> {
        let mut url = format!("{}/subscriptions?page={}", self.api_origin, page.max(1));
        if let Some(st) = status.filter(|s| !s.trim().is_empty()) {
            url.push_str(&format!("&status={st}"));
        }
        let req = HttpRequest::new(HttpMethod::Get, url).with_bearer_auth(&self.access_token);
        let env: BmacPage<BmacSubscription> = self.send_checked(req).await?.parse_json(PROVIDER)?;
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
    async fn lists_supporters_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": [{ "support_id": 12, "supporter_name": "Alex", "support_coffees": 3, "support_currency": "USD" }]
        }))]));
        let client = BuyMeACoffeeClient::new("bmac-tok", mock).unwrap();
        let list = client.list_supporters(1).await.unwrap();
        assert_eq!(list[0].support_id, 12);

        let body = br#"{"type":"donation.created"}"#;
        let sig = hex_encode(&hmac_sha256(b"bmac-sec", body));
        assert!(verify_bmac_webhook_signature("bmac-sec", &sig, body).is_ok());
        assert!(verify_bmac_webhook_signature("bad", &sig, body).is_err());
    }
}
