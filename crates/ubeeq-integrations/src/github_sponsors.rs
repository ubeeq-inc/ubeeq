use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use std::sync::Arc;

const PROVIDER: &str = "github_sponsors";
const GITHUB_GQL_ORIGIN: &str = "https://api.github.com/graphql";

pub const GITHUB_SPONSORS_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

/// Verifies GitHub `X-Hub-Signature-256` (`sha256=<hex>`) in constant time.
pub fn verify_github_sponsors_webhook(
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
                "missing sha256= prefix in X-Hub-Signature-256",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Hub-Signature-256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "GitHub Sponsors webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct GitHubSponsorsClient {
    api_origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl GitHubSponsorsClient {
    pub fn new(
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: GITHUB_GQL_ORIGIN.to_string(),
            access_token: tok,
            transport,
        })
    }

    pub async fn list_sponsorships(
        &self,
        first: u8,
    ) -> Result<serde_json::Value, IntegrationError> {
        let query = "query($first: Int!) { viewer { sponsorshipsAsMaintainer(first: $first) { nodes { isActive tier { name monthlyPriceInCents } sponsorEntity { ... on User { login } ... on Organization { login } } } } } }";
        let req = HttpRequest::new(HttpMethod::Post, self.api_origin.clone())
            .with_bearer_auth(&self.access_token)
            .with_header("user-agent", "ubeeq-integrations")
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "query": query, "variables": { "first": first.clamp(1, 100) } }),
            )?;
        let resp: HttpResponse = self.transport.send(req).await?;
        if !(200..300).contains(&resp.status) {
            return Err(IntegrationError::from_http_status(
                PROVIDER,
                resp.status,
                parse_retry_after_seconds(&resp.headers),
                resp.text(),
            ));
        }
        resp.parse_json(PROVIDER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn lists_sponsorships_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "viewer": { "sponsorshipsAsMaintainer": { "nodes": [{ "isActive": true }] } } }
        }))]));
        let client = GitHubSponsorsClient::new("ghp_tok", mock).unwrap();
        let res = client.list_sponsorships(10).await.unwrap();
        assert_eq!(
            res["data"]["viewer"]["sponsorshipsAsMaintainer"]["nodes"][0]["isActive"],
            true
        );

        let body = br#"{"action":"created"}"#;
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"gh-sec", body)));
        assert!(verify_github_sponsors_webhook("gh-sec", &sig, body).is_ok());
        assert!(verify_github_sponsors_webhook("bad", &sig, body).is_err());
    }
}
