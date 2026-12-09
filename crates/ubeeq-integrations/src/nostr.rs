use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, sha256_hex, validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

const PROVIDER: &str = "nostr";

pub const NOSTR_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::CatalogueImport,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnsignedNostrEvent {
    pub pubkey: String,
    pub created_at: i64,
    pub kind: u32,
    pub tags: Vec<Vec<String>>,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Nip05Response {
    #[serde(default)]
    pub names: BTreeMap<String, String>,
}

/// Computes the canonical NIP-01 SHA-256 event ID (`sha256([0, pubkey, created_at, kind, tags, content])`).
pub fn compute_nip01_event_id(event: &UnsignedNostrEvent) -> Result<String, IntegrationError> {
    let pk = require_non_empty(PROVIDER, "pubkey", &event.pubkey)?;
    let canonical = serde_json::json!([
        0,
        pk,
        event.created_at,
        event.kind,
        event.tags,
        event.content
    ]);
    Ok(sha256_hex(canonical.to_string().as_bytes()))
}

#[derive(Clone)]
pub struct NostrDirectoryClient {
    transport: Arc<dyn HttpTransport>,
}

impl NostrDirectoryClient {
    pub fn new(transport: Arc<dyn HttpTransport>) -> Self {
        Self { transport }
    }

    pub async fn resolve_nip05(
        &self,
        domain: &str,
        name: &str,
    ) -> Result<Option<String>, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, &format!("https://{}", domain.trim()))?;
        let n = require_non_empty(PROVIDER, "name", name)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!("{origin}/.well-known/nostr.json?name={n}"),
        );
        let resp: HttpResponse = self.transport.send(req).await?;
        if !(200..300).contains(&resp.status) {
            return Err(IntegrationError::from_http_status(
                PROVIDER,
                resp.status,
                parse_retry_after_seconds(&resp.headers),
                resp.text(),
            ));
        }
        let body: Nip05Response = resp.parse_json(PROVIDER)?;
        Ok(body.names.get(&n).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::MockTransport;
    use serde_json::json;

    #[tokio::test]
    async fn computes_nip01_id_and_resolves_nip05() {
        let id = compute_nip01_event_id(&UnsignedNostrEvent {
            pubkey: "a".repeat(64),
            created_at: 1_700_000_000,
            kind: 1,
            tags: vec![],
            content: "hello nostr".into(),
        })
        .unwrap();
        assert_eq!(id.len(), 64);

        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "names": { "creator": "b".repeat(64) }
        }))]));
        let client = NostrDirectoryClient::new(mock);
        let pubkey = client
            .resolve_nip05("creator.example", "creator")
            .await
            .unwrap();
        assert_eq!(pubkey, Some("b".repeat(64)));
    }
}
