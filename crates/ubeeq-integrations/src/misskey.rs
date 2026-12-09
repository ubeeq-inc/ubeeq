use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, parse_retry_after_seconds, require_non_empty,
    validate_public_https_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "misskey";

pub const MISSKEY_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct MisskeyCreatedNoteEnvelope {
    #[serde(rename = "createdNote")]
    created_note: MisskeyNote,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MisskeyNote {
    pub id: String,
    pub text: Option<String>,
    pub visibility: Option<String>,
}

/// Verifies Misskey `X-Misskey-Hook-Secret` in constant time.
pub fn verify_misskey_webhook_secret(
    expected_secret: &str,
    provided_header: &str,
) -> Result<(), IntegrationError> {
    let expected = require_non_empty(PROVIDER, "expected_secret", expected_secret)?;
    if !constant_time_eq(expected.as_bytes(), provided_header.trim().as_bytes()) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Misskey webhook secret mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct MisskeyClient {
    origin: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl MisskeyClient {
    pub fn new(
        instance_url: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, instance_url)?;
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            origin,
            access_token: tok,
            transport,
        })
    }

    pub async fn create_note(
        &self,
        text: &str,
        visibility: &str,
        cw: Option<&str>,
    ) -> Result<MisskeyNote, IntegrationError> {
        let body = require_non_empty(PROVIDER, "text", text)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/notes/create", self.origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({ "text": body, "visibility": visibility, "cw": cw }),
        )?;
        let env: MisskeyCreatedNoteEnvelope = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.created_note)
    }

    pub async fn delete_note(&self, note_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "note_id", note_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{}/api/notes/delete", self.origin),
        )
        .with_bearer_auth(&self.access_token)
        .with_json_body(PROVIDER, &serde_json::json!({ "noteId": id }))?;
        self.send_checked(req).await?;
        Ok(())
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
    async fn creates_deletes_note_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(
                json!({ "createdNote": { "id": "n1", "text": "Illustration", "visibility": "public" } }),
            ),
            HttpResponse {
                status: 204,
                headers: Default::default(),
                body: vec![],
            },
        ]));
        let client = MisskeyClient::new("https://misskey.io", "mk-tok", mock).unwrap();
        assert_eq!(
            client
                .create_note("Illustration", "public", None)
                .await
                .unwrap()
                .id,
            "n1"
        );
        client.delete_note("n1").await.unwrap();
        assert!(verify_misskey_webhook_secret("mk-sec", "mk-sec").is_ok());
        assert!(verify_misskey_webhook_secret("mk-sec", "bad").is_err());
    }
}
