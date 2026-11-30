use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, constant_time_eq, hex_decode, hmac_sha256, parse_retry_after_seconds,
    require_non_empty, validate_self_hosted_origin,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PROVIDER: &str = "cal_com";
const DEFAULT_CAL_ORIGIN: &str = "https://api.cal.com/v2";
const CAL_API_VERSION: &str = "2024-08-13";

pub const CAL_COM_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::CatalogueImport,
        IntegrationCapability::Publish,
        IntegrationCapability::RemoteDelete,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::Application,
    owner_model: OwnerModel::Creator,
    connection_model: ConnectionModel::ExternalAccount,
};

#[derive(Debug, Clone, Deserialize)]
struct CalEnvelope<T> {
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalEventType {
    pub id: u64,
    pub slug: String,
    pub title: String,
    #[serde(rename = "lengthInMinutes")]
    pub length_in_minutes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalBooking {
    pub uid: String,
    pub title: Option<String>,
    pub status: String,
    pub start: String,
    pub end: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateCalBookingAttendee {
    pub name: String,
    pub email: String,
    #[serde(rename = "timeZone")]
    pub time_zone: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreateCalBookingRequest {
    #[serde(rename = "eventTypeId")]
    pub event_type_id: u64,
    pub start: String,
    pub attendee: CreateCalBookingAttendee,
}

/// Verifies `X-Cal-Signature-256` (hex HMAC-SHA256) in constant time.
pub fn verify_cal_webhook_signature(
    webhook_secret: &str,
    signature_header: &str,
    raw_body: &[u8],
) -> Result<(), IntegrationError> {
    let secret = require_non_empty(PROVIDER, "webhook_secret", webhook_secret)?;
    let provided = hex_decode(signature_header.trim()).ok_or_else(|| {
        IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "invalid hex in X-Cal-Signature-256",
        )
    })?;
    let expected = hmac_sha256(secret.as_bytes(), raw_body);
    if !constant_time_eq(&expected, &provided) {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::WebhookVerification,
            Some(401),
            "Cal.com webhook signature mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct CalComClient {
    api_origin: String,
    api_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl CalComClient {
    pub fn new(
        api_key: &str,
        custom_base_url: Option<&str>,
        allow_insecure_http: bool,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let key = require_non_empty(PROVIDER, "api_key", api_key)?;
        let origin = match custom_base_url.filter(|s| !s.trim().is_empty()) {
            Some(url) => validate_self_hosted_origin(PROVIDER, url, allow_insecure_http)?,
            None => DEFAULT_CAL_ORIGIN.to_string(),
        };
        Ok(Self {
            api_origin: origin,
            api_key: key,
            transport,
        })
    }

    fn authed(&self, method: HttpMethod, path: &str) -> HttpRequest {
        HttpRequest::new(method, format!("{}/{path}", self.api_origin))
            .with_bearer_auth(&self.api_key)
            .with_header("cal-api-version", CAL_API_VERSION)
    }

    pub async fn list_event_types(&self) -> Result<Vec<CalEventType>, IntegrationError> {
        let req = self.authed(HttpMethod::Get, "event-types");
        let env: CalEnvelope<Vec<CalEventType>> =
            self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn create_booking(
        &self,
        payload: &CreateCalBookingRequest,
    ) -> Result<CalBooking, IntegrationError> {
        require_non_empty(PROVIDER, "start", &payload.start)?;
        let req = self
            .authed(HttpMethod::Post, "bookings")
            .with_json_body(PROVIDER, payload)?;
        let env: CalEnvelope<CalBooking> = self.send_checked(req).await?.parse_json(PROVIDER)?;
        Ok(env.data)
    }

    pub async fn cancel_booking(
        &self,
        booking_uid: &str,
        cancellation_reason: Option<&str>,
    ) -> Result<CalBooking, IntegrationError> {
        let uid = require_non_empty(PROVIDER, "booking_uid", booking_uid)?;
        let req = self
            .authed(HttpMethod::Post, &format!("bookings/{uid}/cancel"))
            .with_json_body(
                PROVIDER,
                &serde_json::json!({ "cancellationReason": cancellation_reason }),
            )?;
        let env: CalEnvelope<CalBooking> = self.send_checked(req).await?.parse_json(PROVIDER)?;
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
    async fn creates_and_cancels_booking_and_verifies_webhook() {
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse::json_ok(json!({
                "data": { "uid": "bk-1", "title": "Portrait Session", "status": "accepted", "start": "2026-12-01T15:00:00Z" }
            })),
            HttpResponse::json_ok(json!({
                "data": { "uid": "bk-1", "title": "Portrait Session", "status": "cancelled", "start": "2026-12-01T15:00:00Z" }
            })),
        ]));
        let client = CalComClient::new("cal_live_key", None, false, mock).unwrap();
        let bk = client
            .create_booking(&CreateCalBookingRequest {
                event_type_id: 5,
                start: "2026-12-01T15:00:00Z".into(),
                attendee: CreateCalBookingAttendee {
                    name: "Client".into(),
                    email: "client@example.com".into(),
                    time_zone: "America/New_York".into(),
                },
            })
            .await
            .unwrap();
        assert_eq!(bk.uid, "bk-1");
        let cancelled = client
            .cancel_booking("bk-1", Some("Rescheduling"))
            .await
            .unwrap();
        assert_eq!(cancelled.status, "cancelled");

        let body = br#"{"triggerEvent":"BOOKING_CREATED"}"#;
        let sig = hex_encode(&hmac_sha256(b"cal-sec", body));
        assert!(verify_cal_webhook_signature("cal-sec", &sig, body).is_ok());
        assert!(verify_cal_webhook_signature("wrong", &sig, body).is_err());
    }
}
