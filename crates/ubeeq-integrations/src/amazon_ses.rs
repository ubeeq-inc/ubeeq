use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, OwnerModel, hex_encode,
    hmac_sha256, parse_retry_after_seconds, require_non_empty, sha256_hex,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;

const PROVIDER: &str = "amazon_ses";

pub const AMAZON_SES_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
    id: PROVIDER,
    capabilities: &[
        IntegrationCapability::Connect,
        IntegrationCapability::Publish,
        IntegrationCapability::WebhookReceive,
    ],
    credential_custody: CredentialCustody::IsolatedBroker,
    owner_model: OwnerModel::Workspace,
    connection_model: ConnectionModel::NativeConnection,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SesSendResponse {
    #[serde(rename = "MessageId")]
    pub message_id: String,
}

/// Pure-Rust Amazon SES v2 API client using AWS SigV4 (`email.<region>.amazonaws.com`).
#[derive(Clone)]
pub struct AmazonSesClient {
    region: String,
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    transport: Arc<dyn HttpTransport>,
}

impl AmazonSesClient {
    pub fn new(
        region: &str,
        access_key_id: &str,
        secret_access_key: &str,
        session_token: Option<&str>,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let reg = require_non_empty(PROVIDER, "region", region)?;
        let ak = require_non_empty(PROVIDER, "access_key_id", access_key_id)?;
        let sk = require_non_empty(PROVIDER, "secret_access_key", secret_access_key)?;
        Ok(Self {
            region: reg,
            access_key_id: ak,
            secret_access_key: sk,
            session_token: session_token
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            transport,
        })
    }

    pub async fn send_simple_email(
        &self,
        from_email: &str,
        to_addresses: &[String],
        subject: &str,
        text_body: &str,
    ) -> Result<SesSendResponse, IntegrationError> {
        let from = require_non_empty(PROVIDER, "from_email", from_email)?;
        let subj = require_non_empty(PROVIDER, "subject", subject)?;
        let payload = serde_json::json!({
            "FromEmailAddress": from,
            "Destination": { "ToAddresses": to_addresses },
            "Content": {
                "Simple": {
                    "Subject": { "Data": subj, "Charset": "UTF-8" },
                    "Body": { "Text": { "Data": text_body, "Charset": "UTF-8" } }
                }
            }
        });
        let body = serde_json::to_vec(&payload).expect("json serializes");
        let req = self.signed_post("/v2/email/outbound-emails", body, OffsetDateTime::now_utc());
        self.send_checked(req).await?.parse_json(PROVIDER)
    }

    fn signed_post(&self, path: &str, body: Vec<u8>, now: OffsetDateTime) -> HttpRequest {
        let host = format!("email.{}.amazonaws.com", self.region);
        let date_stamp = format!(
            "{:04}{:02}{:02}",
            now.year(),
            u8::from(now.month()),
            now.day()
        );
        let amz_date = format!(
            "{date_stamp}T{:02}{:02}{:02}Z",
            now.hour(),
            now.minute(),
            now.second()
        );
        let payload_hash = sha256_hex(&body);
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_string(), "application/json".to_string());
        headers.insert("host".to_string(), host.clone());
        headers.insert("x-amz-date".to_string(), amz_date.clone());
        if let Some(st) = &self.session_token {
            headers.insert("x-amz-security-token".to_string(), st.clone());
        }

        let mut canonical_headers = String::new();
        let mut signed = Vec::new();
        for (k, v) in &headers {
            canonical_headers.push_str(&format!("{k}:{v}\n"));
            signed.push(k.as_str());
        }
        let signed_str = signed.join(";");
        let canonical_req =
            format!("POST\n{path}\n\n{canonical_headers}\n{signed_str}\n{payload_hash}");
        let scope = format!("{date_stamp}/{}/ses/aws4_request", self.region);
        let sts = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_req.as_bytes())
        );
        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_access_key).as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"ses");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let sig = hex_encode(&hmac_sha256(&k_signing, sts.as_bytes()));
        headers.insert(
            "authorization".to_string(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_str}, Signature={sig}",
                self.access_key_id
            ),
        );
        HttpRequest {
            method: HttpMethod::Post,
            url: format!("https://{host}{path}"),
            headers,
            body: Some(body),
        }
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
    async fn signs_and_sends_ses_v2_email() {
        let mock = Arc::new(MockTransport::with_ok(vec![HttpResponse::json_ok(json!({
            "MessageId": "ses-msg-1"
        }))]));
        let client =
            AmazonSesClient::new("us-east-2", "AKIA", "SECRET", None, mock.clone()).unwrap();
        let res = client
            .send_simple_email(
                "no-reply@example.com",
                &["user@example.com".into()],
                "Hi",
                "Body",
            )
            .await
            .unwrap();
        assert_eq!(res.message_id, "ses-msg-1");
        let req = &mock.recorded_requests()[0];
        assert!(req.headers["authorization"].starts_with("AWS4-HMAC-SHA256"));
    }
}
