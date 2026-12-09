use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "cloudflare_registrar";
const CF_API_ORIGIN: &str = "https://api.cloudflare.com/client/v4";

pub const CLOUDFLARE_REGISTRAR_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteUpdate,
        IntegrationCapability::RemoteDelete,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Deserialize)]
struct CfEnvelope<T> {
    success: bool,
    result: Option<T>,
    #[serde(default)]
    errors: Vec<CfApiErrorItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct CfApiErrorItem {
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistrarDomain {
    pub name: String,
    pub status: Option<String>,
    #[serde(default)]
    pub auto_renew: bool,
    #[serde(default)]
    pub locked: bool,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateRegistrarDomainRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_renew: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudflareDnsRecord {
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default)]
    pub ttl: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpsertDnsRecordRequest {
    #[serde(rename = "type")]
    pub record_type: String,
    pub name: String,
    pub content: String,
    pub proxied: bool,
    pub ttl: u32,
}

#[derive(Clone)]
pub struct CloudflareRegistrarClient {
    api_origin: String,
    account_id: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl CloudflareRegistrarClient {
    pub fn new(
        account_id: &str,
        api_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let acct = require_non_empty(PROVIDER, "account_id", account_id)?;
        let tok = require_non_empty(PROVIDER, "api_token", api_token)?;
        Ok(Self {
            api_origin: CF_API_ORIGIN.to_string(),
            account_id: acct,
            api_token: tok,
            transport,
        })
    }

    pub async fn list_domains(&self) -> Result<Vec<RegistrarDomain>, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/accounts/{}/registrar/domains",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token);
        self.send_envelope(req).await
    }

    pub async fn get_domain(&self, domain: &str) -> Result<RegistrarDomain, IntegrationError> {
        let d = require_non_empty(PROVIDER, "domain", domain)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/accounts/{}/registrar/domains/{d}",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token);
        self.send_envelope(req).await
    }

    pub async fn update_domain(
        &self,
        domain: &str,
        payload: &UpdateRegistrarDomainRequest,
    ) -> Result<RegistrarDomain, IntegrationError> {
        let d = require_non_empty(PROVIDER, "domain", domain)?;
        let req = HttpRequest::new(
            HttpMethod::Put,
            format!(
                "{}/accounts/{}/registrar/domains/{d}",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token)
        .with_json_body(PROVIDER, payload)?;
        self.send_envelope(req).await
    }

    pub async fn list_dns_records(
        &self,
        zone_id: &str,
        record_type: Option<&str>,
        name: Option<&str>,
    ) -> Result<Vec<CloudflareDnsRecord>, IntegrationError> {
        let zid = require_non_empty(PROVIDER, "zone_id", zone_id)?;
        let mut qs = Vec::new();
        if let Some(rt) = record_type.filter(|s| !s.trim().is_empty()) {
            qs.push(format!("type={rt}"));
        }
        if let Some(n) = name.filter(|s| !s.trim().is_empty()) {
            qs.push(format!("name={n}"));
        }
        let mut url = format!("{}/zones/{zid}/dns_records", self.api_origin);
        if !qs.is_empty() {
            url.push('?');
            url.push_str(&qs.join("&"));
        }
        let req = HttpRequest::new(HttpMethod::Get, url).with_bearer_auth(&self.api_token);
        self.send_envelope(req).await
    }

    /// Idempotently creates or updates a DNS record matched by `(type, name)`.
    pub async fn upsert_dns_record(
        &self,
        zone_id: &str,
        input: &UpsertDnsRecordRequest,
    ) -> Result<CloudflareDnsRecord, IntegrationError> {
        let zid = require_non_empty(PROVIDER, "zone_id", zone_id)?;
        let existing = self
            .list_dns_records(&zid, Some(&input.record_type), Some(&input.name))
            .await?;
        if let Some(found) = existing.into_iter().next() {
            let req = HttpRequest::new(
                HttpMethod::Put,
                format!("{}/zones/{zid}/dns_records/{}", self.api_origin, found.id),
            )
            .with_bearer_auth(&self.api_token)
            .with_json_body(PROVIDER, input)?;
            self.send_envelope(req).await
        } else {
            let req = HttpRequest::new(
                HttpMethod::Post,
                format!("{}/zones/{zid}/dns_records", self.api_origin),
            )
            .with_bearer_auth(&self.api_token)
            .with_json_body(PROVIDER, input)?;
            self.send_envelope(req).await
        }
    }

    pub async fn delete_dns_record(
        &self,
        zone_id: &str,
        record_id: &str,
    ) -> Result<(), IntegrationError> {
        let zid = require_non_empty(PROVIDER, "zone_id", zone_id)?;
        let rid = require_non_empty(PROVIDER, "record_id", record_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/zones/{zid}/dns_records/{rid}", self.api_origin),
        )
        .with_bearer_auth(&self.api_token);
        let _: serde_json::Value = self.send_envelope(req).await?;
        Ok(())
    }

    async fn send_envelope<T: for<'de> Deserialize<'de>>(
        &self,
        req: HttpRequest,
    ) -> Result<T, IntegrationError> {
        let resp: HttpResponse = self.transport.send(req).await?;
        if !(200..300).contains(&resp.status) {
            return Err(IntegrationError::from_http_status(
                PROVIDER,
                resp.status,
                parse_retry_after_seconds(&resp.headers),
                resp.text(),
            ));
        }
        let env: CfEnvelope<T> = resp.parse_json(PROVIDER)?;
        if !env.success {
            let msg = env
                .errors
                .into_iter()
                .filter_map(|e| e.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                if msg.is_empty() {
                    "cloudflare API returned success=false".into()
                } else {
                    msg
                },
            ));
        }
        env.result.ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "cloudflare response missing result",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn lists_domains_and_idempotently_upserts_dns() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "success": true,
                "result": [{ "name": "creator.example", "status": "active", "auto_renew": true, "locked": true }]
            })),
            HttpResponse::json_ok(json!({
                "success": true,
                "result": [{ "id": "rec-1", "type": "CNAME", "name": "www.creator.example", "content": "old.pages.dev", "proxied": true, "ttl": 1 }]
            })),
            HttpResponse::json_ok(json!({
                "success": true,
                "result": { "id": "rec-1", "type": "CNAME", "name": "www.creator.example", "content": "new.pages.dev", "proxied": true, "ttl": 1 }
            })),
        ]));
        let client = CloudflareRegistrarClient::new("acct-1", "cf-tok", mock.clone()).unwrap();
        let domains = client.list_domains().await.unwrap();
        assert_eq!(domains[0].name, "creator.example");

        let upserted = client
            .upsert_dns_record(
                "zone-1",
                &UpsertDnsRecordRequest {
                    record_type: "CNAME".into(),
                    name: "www.creator.example".into(),
                    content: "new.pages.dev".into(),
                    proxied: true,
                    ttl: 1,
                },
            )
            .await
            .unwrap();
        assert_eq!(upserted.content, "new.pages.dev");
        assert_eq!(mock.recorded_requests()[2].method, HttpMethod::Put);
    }
}
