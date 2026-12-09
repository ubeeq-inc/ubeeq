use crate::common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    OwnerModel, hex_encode, hmac_sha256, parse_retry_after_seconds, require_non_empty, sha256_hex,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use time::OffsetDateTime;

const PROVIDER: &str = "cloudflare_r2";

pub const CLOUDFLARE_R2_INTEGRATION: IntegrationDefinition = IntegrationDefinition {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R2ObjectSummary {
    pub key: String,
    pub size: u64,
    pub etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R2HeadObject {
    pub content_length: Option<u64>,
    pub content_type: Option<String>,
    pub etag: Option<String>,
}

#[derive(Clone)]
pub struct CloudflareR2Client {
    account_id: String,
    bucket: String,
    access_key_id: String,
    secret_access_key: String,
    transport: Arc<dyn HttpTransport>,
}

impl CloudflareR2Client {
    pub fn new(
        account_id: &str,
        bucket: &str,
        access_key_id: &str,
        secret_access_key: &str,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, IntegrationError> {
        let acct = require_non_empty(PROVIDER, "account_id", account_id)?;
        if !acct.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(IntegrationError::new(
                PROVIDER,
                IntegrationErrorKind::Validation,
                None,
                "account_id must be alphanumeric",
            ));
        }
        let bkt = require_non_empty(PROVIDER, "bucket", bucket)?;
        let ak = require_non_empty(PROVIDER, "access_key_id", access_key_id)?;
        let sk = require_non_empty(PROVIDER, "secret_access_key", secret_access_key)?;
        Ok(Self {
            account_id: acct,
            bucket: bkt,
            access_key_id: ak,
            secret_access_key: sk,
            transport,
        })
    }

    pub fn host(&self) -> String {
        format!("{}.r2.cloudflarestorage.com", self.account_id)
    }

    pub async fn put_object(
        &self,
        key: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<Option<String>, IntegrationError> {
        let encoded_key = normalize_key(key)?;
        let path = format!("/{}/{}", self.bucket, encoded_key);
        let mut extra = BTreeMap::new();
        extra.insert("content-type".to_string(), content_type.to_string());
        let req = self.signed_request(
            HttpMethod::Put,
            &path,
            "",
            extra,
            Some(bytes),
            OffsetDateTime::now_utc(),
        );
        let resp = self.send_checked(req).await?;
        Ok(resp.header("etag").map(ToString::to_string))
    }

    pub async fn get_object(&self, key: &str) -> Result<Vec<u8>, IntegrationError> {
        let encoded_key = normalize_key(key)?;
        let path = format!("/{}/{}", self.bucket, encoded_key);
        let req = self.signed_request(
            HttpMethod::Get,
            &path,
            "",
            BTreeMap::new(),
            None,
            OffsetDateTime::now_utc(),
        );
        Ok(self.send_checked(req).await?.body)
    }

    pub async fn head_object(&self, key: &str) -> Result<R2HeadObject, IntegrationError> {
        let encoded_key = normalize_key(key)?;
        let path = format!("/{}/{}", self.bucket, encoded_key);
        let req = self.signed_request(
            HttpMethod::Head,
            &path,
            "",
            BTreeMap::new(),
            None,
            OffsetDateTime::now_utc(),
        );
        let resp = self.send_checked(req).await?;
        Ok(R2HeadObject {
            content_length: resp
                .header("content-length")
                .and_then(|v| v.parse::<u64>().ok()),
            content_type: resp.header("content-type").map(ToString::to_string),
            etag: resp.header("etag").map(ToString::to_string),
        })
    }

    pub async fn delete_object(&self, key: &str) -> Result<(), IntegrationError> {
        let encoded_key = normalize_key(key)?;
        let path = format!("/{}/{}", self.bucket, encoded_key);
        let req = self.signed_request(
            HttpMethod::Delete,
            &path,
            "",
            BTreeMap::new(),
            None,
            OffsetDateTime::now_utc(),
        );
        self.send_checked(req).await?;
        Ok(())
    }

    pub async fn list_objects_v2(
        &self,
        prefix: Option<&str>,
    ) -> Result<Vec<R2ObjectSummary>, IntegrationError> {
        let path = format!("/{}", self.bucket);
        let query = match prefix.filter(|p| !p.is_empty()) {
            Some(p) => format!("list-type=2&prefix={}", uri_encode(p)),
            None => "list-type=2".to_string(),
        };
        let req = self.signed_request(
            HttpMethod::Get,
            &path,
            &query,
            BTreeMap::new(),
            None,
            OffsetDateTime::now_utc(),
        );
        let resp = self.send_checked(req).await?;
        Ok(parse_list_objects_xml(&resp.text()))
    }

    /// Generates an AWS SigV4 presigned URL valid for `expires_seconds` (1..=604800).
    pub fn presign_url(
        &self,
        method: HttpMethod,
        key: &str,
        expires_seconds: u32,
        now: OffsetDateTime,
    ) -> Result<String, IntegrationError> {
        let encoded_key = normalize_key(key)?;
        let expires = expires_seconds.clamp(1, 604_800);
        let host = self.host();
        let path = format!("/{}/{}", self.bucket, encoded_key);
        let (amz_date, date_stamp) = format_sigv4_dates(now);
        let credential_scope = format!("{date_stamp}/auto/s3/aws4_request");
        let credential = format!("{}/{credential_scope}", self.access_key_id);

        let canonical_query = format!(
            "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={}&X-Amz-Date={amz_date}&X-Amz-Expires={expires}&X-Amz-SignedHeaders=host",
            uri_encode(&credential)
        );
        let canonical_request = format!(
            "{}\n{path}\n{canonical_query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD",
            method.as_str()
        );
        let signature = self.sign_canonical(&amz_date, &date_stamp, &canonical_request);
        Ok(format!(
            "https://{host}{path}?{canonical_query}&X-Amz-Signature={signature}"
        ))
    }

    pub fn signed_request(
        &self,
        method: HttpMethod,
        canonical_uri: &str,
        canonical_query: &str,
        mut headers: BTreeMap<String, String>,
        body: Option<Vec<u8>>,
        now: OffsetDateTime,
    ) -> HttpRequest {
        let host = self.host();
        let (amz_date, date_stamp) = format_sigv4_dates(now);
        let payload_hash = sha256_hex(body.as_deref().unwrap_or(&[]));

        headers.insert("host".to_string(), host.clone());
        headers.insert("x-amz-content-sha256".to_string(), payload_hash.clone());
        headers.insert("x-amz-date".to_string(), amz_date.clone());

        let mut canonical_headers = String::new();
        let mut signed_headers = Vec::new();
        for (k, v) in &headers {
            let lk = k.to_ascii_lowercase();
            canonical_headers.push_str(&format!("{lk}:{}\n", v.trim()));
            signed_headers.push(lk);
        }
        let signed_headers_str = signed_headers.join(";");
        let canonical_request = format!(
            "{}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers_str}\n{payload_hash}",
            method.as_str()
        );
        let signature = self.sign_canonical(&amz_date, &date_stamp, &canonical_request);
        let credential_scope = format!("{date_stamp}/auto/s3/aws4_request");
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers_str}, Signature={signature}",
            self.access_key_id
        );
        headers.insert("authorization".to_string(), authorization);

        let url = if canonical_query.is_empty() {
            format!("https://{host}{canonical_uri}")
        } else {
            format!("https://{host}{canonical_uri}?{canonical_query}")
        };
        HttpRequest {
            method,
            url,
            headers,
            body,
        }
    }

    fn sign_canonical(&self, amz_date: &str, date_stamp: &str, canonical_request: &str) -> String {
        let scope = format!("{date_stamp}/auto/s3/aws4_request");
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let k_secret = format!("AWS4{}", self.secret_access_key);
        let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
        let k_region = hmac_sha256(&k_date, b"auto");
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()))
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

fn normalize_key(key: &str) -> Result<String, IntegrationError> {
    let trimmed = key.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(IntegrationError::new(
            PROVIDER,
            IntegrationErrorKind::Validation,
            None,
            "object key must not be empty",
        ));
    }
    Ok(trimmed
        .split('/')
        .map(uri_encode)
        .collect::<Vec<_>>()
        .join("/"))
}

fn format_sigv4_dates(dt: OffsetDateTime) -> (String, String) {
    let date_stamp = format!("{:04}{:02}{:02}", dt.year(), u8::from(dt.month()), dt.day());
    let amz_date = format!(
        "{date_stamp}T{:02}{:02}{:02}Z",
        dt.hour(),
        dt.minute(),
        dt.second()
    );
    (amz_date, date_stamp)
}

fn uri_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn parse_list_objects_xml(xml: &str) -> Vec<R2ObjectSummary> {
    let mut items = Vec::new();
    for chunk in xml.split("<Contents>").skip(1) {
        let Some(end) = chunk.find("</Contents>") else {
            continue;
        };
        let block = &chunk[..end];
        if let Some(key) = extract_xml_tag(block, "Key") {
            let size = extract_xml_tag(block, "Size")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let etag = extract_xml_tag(block, "ETag");
            items.push(R2ObjectSummary { key, size, etag });
        }
    }
    items
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    Some(block[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::MockTransport;

    #[tokio::test]
    async fn sigv4_put_list_and_presign() {
        let mut put_headers = BTreeMap::new();
        put_headers.insert("etag".into(), "\"etag-1\"".into());
        let list_xml = "<ListBucketResult><Contents><Key>works/a.png</Key><Size>1234</Size><ETag>\"e1\"</ETag></Contents></ListBucketResult>";
        let mock = Arc::new(MockTransport::with_ok(vec![
            HttpResponse {
                status: 200,
                headers: put_headers,
                body: vec![],
            },
            HttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: list_xml.as_bytes().to_vec(),
            },
        ]));

        let client =
            CloudflareR2Client::new("acct123", "creator-media", "AKIA", "SECRET", mock.clone())
                .unwrap();
        let etag = client
            .put_object("works/a.png", "image/png", b"png".to_vec())
            .await
            .unwrap();
        assert_eq!(etag.as_deref(), Some("\"etag-1\""));

        let items = client.list_objects_v2(Some("works/")).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "works/a.png");
        assert_eq!(items[0].size, 1234);

        let fixed_time = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let presigned = client
            .presign_url(HttpMethod::Get, "works/a.png", 900, fixed_time)
            .unwrap();
        assert!(presigned.starts_with(
            "https://acct123.r2.cloudflarestorage.com/creator-media/works/a.png?X-Amz-Algorithm=AWS4-HMAC-SHA256"
        ));
        assert!(presigned.contains("&X-Amz-Signature="));
    }
}
