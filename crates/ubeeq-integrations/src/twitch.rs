use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "twitch";
const TWITCH_API_ORIGIN: &str = "https://api.twitch.tv/helix";

pub const TWITCH_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::EngagementRead,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct TwitchData<T> {
    data: Vec<T>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TwitchStream {
    pub id: String,
    pub user_id: String,
    pub user_login: String,
    pub title: String,
    #[serde(default)]
    pub viewer_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TwitchClip {
    pub id: String,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub view_count: u64,
}

/// Verifies Twitch EventSub `Twitch-Eventsub-Message-Signature` (`sha256=<hex>`) in constant time.
pub fn verify_twitch_eventsub_signature(
    secret: &str,
    message_id: &str,
    message_timestamp: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let sec = require_non_empty(PROVIDER, "secret", secret)?;
    let hex_part = signature_header
        .trim()
        .strip_prefix("sha256=")
        .ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::WebhookVerification,
                Some(401),
                "missing sha256= prefix in Twitch EventSub signature",
            )
        })?;
    let provided = hex_decode(hex_part).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in Twitch EventSub signature",
        )
    })?;
    let mut msg = format!("{}{}", message_id.trim(), message_timestamp.trim()).into_bytes();
    msg.extend_from_slice(raw_body);
    let expected = hmac_sha256(sec.as_bytes(), &msg);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Twitch EventSub signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct TwitchClient {
    api_origin: String,
    client_id: String,
    access_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl TwitchClient {
    pub fn new(
        client_id: &str,
        access_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let cid = require_non_empty(PROVIDER, "client_id", client_id)?;
        let tok = require_non_empty(PROVIDER, "access_token", access_token)?;
        Ok(Self {
            api_origin: TWITCH_API_ORIGIN.to_string(),
            client_id: cid,
            access_token: tok,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_header("client-id", self.client_id.clone())
            .with_bearer_auth(&self.access_token)
    }

    pub async fn get_streams(&self, user_id: &str) -> Result<Vec<TwitchStream>, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "user_id", user_id)?;
        let req = self.authed(HttpMethod::Get, &format!("streams?user_id={uid}"));
        let env: TwitchData<TwitchStream> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn list_clips(
        &self,
        broadcaster_id: &str,
        first: u8,
    ) -> Result<Vec<TwitchClip>, IntegrationError> {
        let bid = require_non_empty(PROVIDER, "broadcaster_id", broadcaster_id)?;
        let req = self.authed(
            HttpMethod::Get,
            &format!("clips?broadcaster_id={bid}&first={}", first.clamp(1, 100)),
        );
        let env: TwitchData<TwitchClip> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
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
    async fn fetches_streams_and_verifies_eventsub() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "data": [{ "id": "s1", "user_id": "42", "user_login": "creator", "title": "Live Art", "viewer_count": 250 }]
        }))]));
        let client = TwitchClient::new("cid", "tok", mock).unwrap();
        let streams = client.get_streams("42").await.unwrap();
        assert_eq!(streams[0].viewer_count, 250);

        let body = br#"{"subscription":{"type":"stream.online"}}"#;
        let mut msg = b"msg-12026-11-30T00:00:00Z".to_vec();
        msg.extend_from_slice(body);
        let sig = format!("sha256={}", hex_encode(&hmac_sha256(b"tw-sec", &msg)));
        assert!(
            verify_twitch_eventsub_signature("tw-sec", "msg-1", "2026-11-30T00:00:00Z", &sig, body)
                .is_ok()
        );
        assert!(
            verify_twitch_eventsub_signature("bad", "msg-1", "2026-11-30T00:00:00Z", &sig, body)
                .is_err()
        );
    }
}
