use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "lemon_squeezy";
const LS_API_ORIGIN: &str = "https://api.lemonsqueezy.com/v1";

pub const LEMON_SQUEEZY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct LsListEnvelope<T> {
    data: Vec<LsResource<T>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LsResource<T> {
    pub id: String,
    pub attributes: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LemonSqueezyStore {
    pub name: String,
    pub slug: String,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LemonSqueezyProduct {
    pub store_id: u64,
    pub name: String,
    pub slug: String,
    pub status: String,
    pub price: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LemonSqueezyLicenseValidation {
    pub valid: bool,
    pub error: Option<String>,
}

/// Verifies Lemon Squeezy `X-Signature` (hex HMAC-SHA256) in constant time.
pub fn verify_lemon_squeezy_webhook_signature(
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
            "invalid hex in X-Signature",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Lemon Squeezy webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct LemonSqueezyClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl LemonSqueezyClient {
    pub fn new(api_key: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        Ok(Self {
            api_origin: LS_API_ORIGIN.to_string(),
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_bearer_auth(&self.api_key)
            .with_header("accept", "application/vnd.api+json")
    }

    pub async fn list_stores(
        &self,
    ) -> Result<Vec<LsResource<LemonSqueezyStore>>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "stores");
        let env: LsListEnvelope<LemonSqueezyStore> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn list_products(
        &self,
        store_id: Option<u64>,
    ) -> Result<Vec<LsResource<LemonSqueezyProduct>>, IntegrationError> {
        let path = match store_id {
            Some(sid) => format!("products?filter[store_id]={sid}"),
            None => "products".to_string(),
        };
        let req = self.authed(HttpMethod::Get, &path);
        let env: LsListEnvelope<LemonSqueezyProduct> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn validate_license_key(
        &self,
        license_key: &str,
        instance_id: Option<&str>,
    ) -> Result<LemonSqueezyLicenseValidation, IntegrationError> {
        let key = require_non_empty(PROVIDER, "license_key", license_key)?;
        let mut params = vec![("license_key", key)];
        if let Some(iid) = instance_id.filter(|s| !s.trim().is_empty()) {
            params.push(("instance_id", iid.to_string()));
        }
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/licenses/validate", self.api_origin),
        )
        .with_header("accept", "application/json")
        .with_form_body(&params);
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
    async fn lists_stores_validates_license_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "data": [{ "id": "1", "attributes": { "name": "Creator Store", "slug": "creator", "currency": "USD" } }]
            })),
            HttpResponse::json_ok(json!({ "valid": true, "error": null })),
        ]));
        let client = LemonSqueezyClient::new("ls_api_key", mock).unwrap();
        let stores = client.list_stores().await.unwrap();
        assert_eq!(stores[0].attributes.slug, "creator");
        let lic = client.validate_license_key("LIC-123", None).await.unwrap();
        assert!(lic.valid);

        let body = br#"{"meta":{"event_name":"order_created"}}"#;
        let sig = hex_encode(&hmac_sha256(b"ls-secret", body));
        assert!(verify_lemon_squeezy_webhook_signature("ls-secret", &sig, body).is_ok());
        assert!(verify_lemon_squeezy_webhook_signature("wrong", &sig, body).is_err());
    }
}
