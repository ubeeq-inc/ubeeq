use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "foundry_vtt";
const FOUNDRY_RELEASE_API: &str = "https://foundryvtt.com/_api/packages/release_version/";

pub const FOUNDRY_VTT_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FoundryReleaseRequest {
    pub id: String,
    pub dry_run: bool,
    pub release: FoundryReleaseMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FoundryReleaseMeta {
    pub version: String,
    pub manifest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub compatibility: serde_json::Value,
}

#[derive(Clone)]
pub struct FoundryVttClient {
    release_endpoint: String,
    package_release_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl FoundryVttClient {
    pub fn new(
        package_release_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "package_release_token", package_release_token)?;
        Ok(Self {
            release_endpoint: FOUNDRY_RELEASE_API.to_string(),
            package_release_token: tok,
            transport,
        })
    }

    pub async fn publish_release(
        &self,
        payload: &FoundryReleaseRequest,
    ) -> Result<serde_json::Value, IntegrationError> {
        require_non_empty(PROVIDER, "id", &payload.id)?;
        require_non_empty(PROVIDER, "version", &payload.release.version)?;
        if !payload.release.manifest.starts_with("https://") {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "Foundry VTT manifest URL must use https://",
            ));
        }
        let req = HttpRequest::new(HttpMethod::Post, self.release_endpoint.clone())
            .with_header("authorization", self.package_release_token.clone())
            .with_json_body(PROVIDER, payload)?;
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
    async fn publishes_package_release() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "status": "success", "page": "https://foundryvtt.com/packages/my-pack"
        }))]));
        let client = FoundryVttClient::new("fvtt_tok", mock).unwrap();
        let res = client
            .publish_release(&FoundryReleaseRequest {
                id: "my-pack".into(),
                dry_run: true,
                release: FoundryReleaseMeta {
                    version: "1.0.0".into(),
                    manifest: "https://cdn.example/module.json".into(),
                    notes: Some("Initial".into()),
                    compatibility: json!({ "minimum": "12", "verified": "12" }),
                },
            })
            .await
            .unwrap();
        assert_eq!(res["status"], "success");
    }
}
