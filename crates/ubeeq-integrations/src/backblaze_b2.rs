use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel,
    parse_retry_after_seconds, require_non_empty, validate_public_https_origin,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "backblaze_b2";
const B2_AUTH_URL: &str = "https://api.backblazeb2.com/b2api/v3/b2_authorize_account";

pub const BACKBLAZE_B2_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::CatalogueImport,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct B2Authorization {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "authorizationToken")]
    pub authorization_token: String,
    #[serde(rename = "apiInfo")]
    pub api_info: B2ApiInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct B2ApiInfo {
    #[serde(rename = "storageApi")]
    pub storage_api: B2StorageApi,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct B2StorageApi {
    #[serde(rename = "apiUrl")]
    pub api_url: String,
    #[serde(rename = "downloadUrl")]
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct B2UploadUrl {
    #[serde(rename = "bucketId")]
    pub bucket_id: String,
    #[serde(rename = "uploadUrl")]
    pub upload_url: String,
    #[serde(rename = "authorizationToken")]
    pub authorization_token: String,
}

#[derive(Clone)]
pub struct BackblazeB2Client {
    key_id: String,
    application_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl BackblazeB2Client {
    pub fn new(
        key_id: &str,
        application_key: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let kid = require_non_empty(PROVIDER, "key_id", key_id)?;
        let app_key = require_non_empty(PROVIDER, "application_key", application_key)?;
        Ok(Self {
            key_id: kid,
            application_key: app_key,
            transport,
        })
    }

    pub async fn authorize_account(&self) -> Result<B2Authorization, IntegrationError> {
        let auth = format!(
            "Basic {}",
            BASE64.encode(format!("{}:{}", self.key_id, self.application_key))
        );
        let req = HttpRequest::new(HttpMethod::Get, B2_AUTH_URL).with_header("authorization", auth);
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn get_upload_url(
        &self,
        api_url: &str,
        auth_token: &str,
        bucket_id: &str,
    ) -> Result<B2UploadUrl, IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, api_url)?;
        let tok = require_non_empty(PROVIDER, "auth_token", auth_token)?;
        let bid = require_non_empty(PROVIDER, "bucket_id", bucket_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{origin}/b2api/v3/b2_get_upload_url"),
        )
        .with_header("authorization", tok)
        .with_json_body(PROVIDER, &serde_json::json!({ "bucketId": bid }))?;
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    pub async fn delete_file_version(
        &self,
        api_url: &str,
        auth_token: &str,
        file_name: &str,
        file_id: &str,
    ) -> Result<(), IntegrationError> {
        let origin = validate_public_https_origin(PROVIDER, api_url)?;
        let tok = require_non_empty(PROVIDER, "auth_token", auth_token)?;
        let name = require_non_empty(PROVIDER, "file_name", file_name)?;
        let id = require_non_empty(PROVIDER, "file_id", file_id)?;
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!("{origin}/b2api/v3/b2_delete_file_version"),
        )
        .with_header("authorization", tok)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({ "fileName": name, "fileId": id }),
        )?;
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
    async fn authorizes_and_requests_upload_url() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "accountId": "acct1",
                "authorizationToken": "tok1",
                "apiInfo": { "storageApi": { "apiUrl": "https://api005.backblazeb2.com", "downloadUrl": "https://f005.backblazeb2.com" } }
            })),
            HttpResponse::json_ok(json!({
                "bucketId": "bkt1",
                "uploadUrl": "https://pod.backblazeb2.com/b2api/v3/b2_upload_file/1",
                "authorizationToken": "up-tok"
            })),
        ]));
        let client = BackblazeB2Client::new("kid", "appkey", mock).unwrap();
        let auth = client.authorize_account().await.unwrap();
        let up = client
            .get_upload_url(
                &auth.api_info.storage_api.api_url,
                &auth.authorization_token,
                "bkt1",
            )
            .await
            .unwrap();
        assert_eq!(up.bucket_id, "bkt1");
    }
}
