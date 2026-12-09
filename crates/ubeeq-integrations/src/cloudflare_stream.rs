use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "cloudflare_stream";
const CF_API_ORIGIN: &str = "https://api.cloudflare.com/client/v4";

pub const CLOUDFLARE_STREAM_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Deserialize)]
struct CfStreamEnvelope<T> {
    success: bool,
    result: Option<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CfStreamDirectUpload {
    pub uid: String,
    #[serde(rename = "uploadURL")]
    pub upload_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CfStreamVideo {
    pub uid: String,
    #[serde(rename = "readyToStream", default)]
    pub ready_to_stream: bool,
    #[serde(rename = "requireSignedURLs", default)]
    pub require_signed_urls: bool,
}

/// Verifies Cloudflare Stream `Webhook-Signature` (`time=<unix>,sig1=<hex>`) in constant time.
pub fn verify_cf_stream_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let mut time_val: Option<i64> = None;
    let mut sig1: Option<Vec<u8>> = None;
    for part in signature_header.split(',') {
        let mut kv = part.trim().splitn(2, '=');
        match (kv.next().unwrap_or(""), kv.next().unwrap_or("")) {
            ("time", v) => time_val = v.parse::<i64>().ok(),
            ("sig1", v) => sig1 = hex_decode(v),
            _ => {}
        }
    }
    let ts = time_val.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing time in Webhook-Signature",
        )
    })?;
    if (now_unix_seconds - ts).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Webhook-Signature outside replay window",
        ));
    }
    let provided = sig1.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing sig1 in Webhook-Signature",
        )
    })?;
    let mut payload = format!("{ts}.").into_bytes();
    payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &payload);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Cloudflare Stream webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct CloudflareStreamClient {
    api_origin: String,
    account_id: String,
    api_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl CloudflareStreamClient {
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

    pub async fn create_direct_upload(
        &self,
        max_duration_seconds: u32,
        require_signed_urls: bool,
    ) -> Result<CfStreamDirectUpload, IntegrationError> {
        let req = HttpRequest::new(
            HttpMethod::Post,
            format!(
                "{}/accounts/{}/stream/direct_upload",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token)
        .with_json_body(
            PROVIDER,
            &serde_json::json!({
                "maxDurationSeconds": max_duration_seconds.max(1),
                "requireSignedURLs": require_signed_urls
            }),
        )?;
        self.send_envelope(req).await
    }

    pub async fn get_video(&self, uid: &str) -> Result<CfStreamVideo, IntegrationError> {
        let id = require_non_empty(PROVIDER, "uid", uid)?;
        let req = HttpRequest::new(
            HttpMethod::Get,
            format!(
                "{}/accounts/{}/stream/{id}",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token);
        self.send_envelope(req).await
    }

    pub async fn delete_video(&self, uid: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "uid", uid)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!(
                "{}/accounts/{}/stream/{id}",
                self.api_origin, self.account_id
            ),
        )
        .with_bearer_auth(&self.api_token);
        let resp = self.transport.send(req).await?;
        if (200..300).contains(&resp.status) {
            return Ok(());
        }
        Err(IntegrationError::from_http_status(
            PROVIDER,
            resp.status,
            parse_retry_after_seconds(&resp.headers),
            resp.text(),
        ))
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
        let env: CfStreamEnvelope<T> = resp.parse_json(PROVIDER)?;
        if !env.success {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "cloudflare stream returned success=false",
            ));
        }
        env.result.ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "cloudflare stream missing result",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn creates_direct_upload_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "success": true,
            "result": { "uid": "vid-1", "uploadURL": "https://upload.videodelivery.net/1" }
        }))]));
        let client = CloudflareStreamClient::new("acct", "tok", mock).unwrap();
        let up = client.create_direct_upload(3600, true).await.unwrap();
        assert_eq!(up.uid, "vid-1");

        let body = br#"{"uid":"vid-1","readyToStream":true}"#;
        let ts = 1_700_000_000i64;
        let signed = format!("{ts}.{}", std::str::from_utf8(body).unwrap());
        let hdr = format!(
            "time={ts},sig1={}",
            hex_encode(&hmac_sha256(b"cf-sec", signed.as_bytes()))
        );
        assert!(verify_cf_stream_webhook_signature("cf-sec", &hdr, body, ts + 20, 300).is_ok());
        assert!(verify_cf_stream_webhook_signature("bad", &hdr, body, ts + 20, 300).is_err());
    }
}
