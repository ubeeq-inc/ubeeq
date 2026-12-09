use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, parse_retry_after_seconds, require_non_empty,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "telegram";
const TELEGRAM_API_ORIGIN: &str = "https://api.telegram.org";

pub const TELEGRAM_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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
struct TelegramEnvelope<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
    error_code: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TelegramBotUser {
    pub id: i64,
    pub is_bot: bool,
    pub first_name: String,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TelegramMessage {
    pub message_id: i64,
    pub date: i64,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendTelegramMessageRequest {
    pub chat_id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_notification: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendTelegramPhotoRequest {
    pub chat_id: String,
    pub photo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_spoiler: Option<bool>,
}

/// Verifies `X-Telegram-Bot-Api-Secret-Token` in constant time.
pub fn verify_telegram_webhook_secret(
    expected_secret: &str,
    provided_header: &str,
) -> Result<(), IntegrationError> {
    let expected = require_non_empty(PROVIDER, "expected_secret", expected_secret)?;
    if !constant_time_eq(expected.as_bytes(), provided_header.trim().as_bytes()) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "telegram webhook secret token mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct TelegramClient {
    api_origin: String,
    bot_token: String,
    transport: Arc<dyn HttpTransport>,
}

impl TelegramClient {
    pub fn new(
        bot_token: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let token = require_non_empty(PROVIDER, "bot_token", bot_token)?;
        Ok(Self {
            api_origin: TELEGRAM_API_ORIGIN.to_string(),
            bot_token: token,
            transport,
        })
    }

    fn endpoint(&self, method: &str) -> String {
        format!("{}/bot{}/{method}", self.api_origin, self.bot_token)
    }

    pub async fn get_me(&self) -> Result<TelegramBotUser, IntegrationError> {
        let req = HttpRequest::new(HttpMethod::Get, self.endpoint("getMe"));
        self.send_envelope(req).await
    }

    pub async fn send_message(
        &self,
        payload: &SendTelegramMessageRequest,
    ) -> Result<TelegramMessage, IntegrationError> {
        require_non_empty(PROVIDER, "chat_id", &payload.chat_id)?;
        require_non_empty(PROVIDER, "text", &payload.text)?;
        let req = HttpRequest::new(HttpMethod::Post, self.endpoint("sendMessage"))
            .with_json_body(PROVIDER, payload)?;
        self.send_envelope(req).await
    }

    pub async fn send_photo(
        &self,
        payload: &SendTelegramPhotoRequest,
    ) -> Result<TelegramMessage, IntegrationError> {
        require_non_empty(PROVIDER, "chat_id", &payload.chat_id)?;
        require_non_empty(PROVIDER, "photo", &payload.photo)?;
        let req = HttpRequest::new(HttpMethod::Post, self.endpoint("sendPhoto"))
            .with_json_body(PROVIDER, payload)?;
        self.send_envelope(req).await
    }

    pub async fn delete_message(
        &self,
        chat_id: &str,
        message_id: i64,
    ) -> Result<bool, IntegrationError> {
        let cid = require_non_empty(PROVIDER, "chat_id", chat_id)?;
        let req = HttpRequest::new(HttpMethod::Post, self.endpoint("deleteMessage"))
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "chat_id": cid, "message_id": message_id }),
            )?;
        self.send_envelope(req).await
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
                "telegram API request failed",
            ));
        }
        let env: TelegramEnvelope<T> = resp.parse_json(PROVIDER)?;
        if !env.ok {
            let status = env.error_code.unwrap_or(resp.status);
            return Err(IntegrationError::from_http_status(
                PROVIDER,
                status,
                parse_retry_after_seconds(&resp.headers),
                env.description.unwrap_or_else(|| "telegram error".into()),
            ));
        }
        env.result.ok_or_else(|| {
            IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Permanent,
                Some(resp.status),
                "telegram response missing result payload",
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
    async fn sends_deletes_and_verifies_webhook_secret() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "ok": true,
                "result": { "id": 123, "is_bot": true, "first_name": "CreatorBot", "username": "creator_bot" }
            })),
            HttpResponse::json_ok(json!({
                "ok": true,
                "result": { "message_id": 55, "date": 1700000000, "text": "Hello channel!" }
            })),
            HttpResponse::json_ok(json!({ "ok": true, "result": true })),
        ]));
        let client = TelegramClient::new("12345:BOT_SECRET", mock).unwrap();
        let bot = client.get_me().await.unwrap();
        assert_eq!(bot.username.as_deref(), Some("creator_bot"));

        let msg = client
            .send_message(&SendTelegramMessageRequest {
                chat_id: "@my_channel".into(),
                text: "Hello channel!".into(),
                parse_mode: None,
                disable_notification: Some(false),
            })
            .await
            .unwrap();
        assert_eq!(msg.message_id, 55);
        assert!(client.delete_message("@my_channel", 55).await.unwrap());

        assert!(verify_telegram_webhook_secret("wh-sec-1", "wh-sec-1").is_ok());
        assert!(verify_telegram_webhook_secret("wh-sec-1", "wrong").is_err());
    }
}
