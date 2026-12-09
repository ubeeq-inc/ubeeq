use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "mux";
const MUX_API_ORIGIN: &str = "https://api.mux.com/video/v1";

pub const MUX_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct MuxEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MuxAsset {
    pub id: String,
    pub status: String,
    pub passthrough: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MuxDirectUpload {
    pub id: String,
    pub url: String,
    pub status: String,
}

/// Verifies `Mux-Signature` (`t=<unix>,v1=<hex>`) in constant time with replay-window enforcement.
pub fn verify_mux_webhook_signature(
    signing_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
    now_unix_seconds: i64,
    tolerance_seconds: i64,
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "signing_secret", signing_secret)?;
    let mut ts: Option<i64> = None;
    let mut sigs: Vec<Vec<u8>> = Vec::new();
    for part in signature_header.split(',') {
        let mut kv = part.trim().splitn(2, '=');
        match (kv.next().unwrap_or(""), kv.next().unwrap_or("")) {
            ("t", v) => ts = v.parse::<i64>().ok(),
            ("v1", v) => {
                if let Some(bytes) = hex_decode(v) {
                    sigs.push(bytes);
                }
            }
            _ => {}
        }
    }
    let timestamp = ts.ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "missing timestamp in Mux-Signature",
        )
    })?;
    if (now_unix_seconds - timestamp).abs() > tolerance_seconds {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Mux-Signature timestamp outside replay window",
        ));
    }
    let mut payload = format!("{timestamp}.").into_bytes();
    payload.extend_from_slice(raw_body);
    let expected = hmac_sha256(secret.as_bytes(), &payload);
    if sigs.iter().any(|s| constant_time_eq(&expected, s)) {
        Ok(())
    } else {
        Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Mux-Signature verification failed",
        ))
    }
}

#[derive(Clone)]
pub struct MuxClient {
    api_origin: String,
    auth_header: String,
    transport: Arc<dyn HttpTransport>,
}

impl MuxClient {
    pub fn new(
        token_id: &str,
        token_secret: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let id = require_non_empty(PROVIDER, "token_id", token_id)?;
        let sec = require_non_empty(PROVIDER, "token_secret", token_secret)?;
        Ok(Self {
            api_origin: MUX_API_ORIGIN.to_string(),
            auth_header: format!("Basic {}", BASE64.encode(format!("{id}:{sec}"))),
            transport,
        })
    }

    pub async fn create_direct_upload(
        &self,
        cors_origin: &str,
        passthrough: Option<&str>,
    ) -> Result<MuxDirectUpload, IntegrationError> {
        let origin = require_non_empty(PROVIDER, "cors_origin", cors_origin)?;
        let mut new_asset = serde_json::json!({ "playback_policy": ["signed"] });
        if let Some(p) = passthrough.filter(|s| !s.trim().is_empty()) {
            new_asset["passthrough"] = serde_json::json!(p);
        }
        let req = HttpRequest::new(HttpMethod::Post, format!("{}/uploads", self.api_origin))
            .with_header("authorization", self.auth_header.clone())
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "cors_origin": origin, "new_asset_settings": new_asset }),
            )?;
        let env: MuxEnvelope<MuxDirectUpload> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn get_asset(&self, asset_id: &str) -> Result<MuxAsset, IntegrationError> {
        let id = require_non_empty(PROVIDER, "asset_id", asset_id)?;
        let req = HttpRequest::new(HttpMethod::Get, format!("{}/assets/{id}", self.api_origin))
            .with_header("authorization", self.auth_header.clone());
        let env: MuxEnvelope<MuxAsset> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn delete_asset(&self, asset_id: &str) -> Result<(), IntegrationError> {
        let id = require_non_empty(PROVIDER, "asset_id", asset_id)?;
        let req = HttpRequest::new(
            HttpMethod::Delete,
            format!("{}/assets/{id}", self.api_origin),
        )
        .with_header("authorization", self.auth_header.clone());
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
    use crate::common::{MockTransport, hex_encode};
    use serde_json::json;

    #[tokio::test]
    async fn creates_direct_upload_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": { "id": "up1", "url": "https://storage.googleapis.com/mux-up", "status": "waiting" }
        }))]));
        let client = MuxClient::new("tid", "tsec", mock).unwrap();
        let up = client
            .create_direct_upload("https://studio.example", Some("work-9"))
            .await
            .unwrap();
        assert_eq!(up.id, "up1");

        let body = br#"{"type":"video.asset.ready"}"#;
        let ts = 1_700_000_000i64;
        let signed = format!("{ts}.{}", std::str::from_utf8(body).unwrap());
        let hdr = format!(
            "t={ts},v1={}",
            hex_encode(&hmac_sha256(b"mux-sec", signed.as_bytes()))
        );
        assert!(verify_mux_webhook_signature("mux-sec", &hdr, body, ts + 10, 300).is_ok());
        assert!(verify_mux_webhook_signature("mux-sec", &hdr, body, ts + 500, 300).is_err());
    }
}
