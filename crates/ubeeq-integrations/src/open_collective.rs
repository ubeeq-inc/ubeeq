use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "open_collective";
const OC_GQL_ORIGIN: &str = "https://api.opencollective.com/graphql/v2";

pub const OPEN_COLLECTIVE_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenCollectiveSummary {
    pub id: String,
    pub slug: String,
    pub name: String,
}

#[derive(Clone)]
pub struct OpenCollectiveClient {
    api_origin: String,
    personal_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl OpenCollectiveClient {
    pub fn new(
        personal_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let tok = require_non_empty(PROVIDER, "personal_token", personal_token)?;
        Ok(Self {
            api_origin: OC_GQL_ORIGIN.to_string(),
            personal_token: tok,
            transport,
        })
    }

    pub async fn get_collective(
        &self,
        slug: &str,
    ) -> Result<OpenCollectiveSummary, IntegrationError> {
        let s = require_non_empty(PROVIDER, "slug", slug)?;
        let query = "query Collective($slug: String!) { collective(slug: $slug) { id slug name } }";
        let data = self
            .graphql(query, serde_json::json!({ "slug": s }))
            .await?;
        let val = data.get("collective").cloned().ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::NotFound,
                Some(404),
                "collective not found",
            )
        })?;
        serde_json::from_value(val).map_err(|e| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(200),
                format!("invalid collective payload: {e}"),
            )
        })
    }

    pub async fn graphql(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Post, self.api_origin.clone())
            .with_header("personal-token", self.personal_token.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "query": query, "variables": variables }),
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
        let body: serde_json::Value = resp.parse_json(PROVIDER)?;
        body.get("data").cloned().ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "Open Collective GraphQL response missing data",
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
    async fn fetches_collective_via_graphql() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "collective": { "id": "oc1", "slug": "ubeeq", "name": "Ubeeq" } }
        }))]));
        let client = OpenCollectiveClient::new("oc-tok", mock).unwrap();
        let col = client.get_collective("ubeeq").await.unwrap();
        assert_eq!(col.slug, "ubeeq");
    }
}
