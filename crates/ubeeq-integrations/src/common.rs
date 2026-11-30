use ring::hmac;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use url::Url;

pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 1024 * 1024; // 1 MiB

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationCapability {
    Connect,
    CatalogueImport,
    SourceMigration,
    Publish,
    RemoteUpdate,
    RemoteDelete,
    EngagementRead,
    EngagementWrite,
    WebhookReceive,
    Reconcile,
    AnnouncementImport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialCustody {
    Application,
    IsolatedBroker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerModel {
    Creator,
    User,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionModel {
    ExternalAccount,
    NativeConnection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IntegrationDefinition {
    pub id: &'static str,
    pub capabilities: &'static [IntegrationCapability],
    pub credential_custody: CredentialCustody,
    pub owner_model: OwnerModel,
    pub connection_model: ConnectionModel,
}

impl IntegrationDefinition {
    pub fn supports(&self, capability: IntegrationCapability) -> bool {
        self.capabilities.contains(&capability)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationErrorKind {
    Authentication,
    Permission,
    RateLimit,
    NotFound,
    Validation,
    PreflightBlocked,
    AmbiguousSubmission,
    Transient,
    Permanent,
    WebhookVerification,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationError {
    pub provider: &'static str,
    pub kind: IntegrationErrorKind,
    pub status: Option<u16>,
    pub retry_after_seconds: Option<u64>,
    pub message: String,
}

impl IntegrationError {
    pub fn new(
        provider: &'static str,
        kind: IntegrationErrorKind,
        status: Option<u16>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            provider,
            kind,
            status,
            retry_after_seconds: None,
            message: message.into(),
        }
    }

    pub fn with_retry_after(mut self, seconds: Option<u64>) -> Self {
        self.retry_after_seconds = seconds;
        self
    }

    pub fn from_http_status(
        provider: &'static str,
        status: u16,
        retry_after_seconds: Option<u64>,
        detail: impl Into<String>,
    ) -> Self {
        let kind = classify_http_status(status);
        Self {
            provider,
            kind,
            status: Some(status),
            retry_after_seconds,
            message: sanitize_error_detail(&detail.into()),
        }
    }
}

impl fmt::Display for IntegrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(code) => write!(
                f,
                "[{}] {:?} (HTTP {}): {}",
                self.provider, self.kind, code, self.message
            ),
            None => write!(f, "[{}] {:?}: {}", self.provider, self.kind, self.message),
        }
    }
}

impl std::error::Error for IntegrationError {}

pub fn classify_http_status(status: u16) -> IntegrationErrorKind {
    match status {
        401 => IntegrationErrorKind::Authentication,
        403 => IntegrationErrorKind::Permission,
        404 => IntegrationErrorKind::NotFound,
        408 | 425 | 500..=599 => IntegrationErrorKind::Transient,
        429 => IntegrationErrorKind::RateLimit,
        400..=499 => IntegrationErrorKind::Permanent,
        _ => IntegrationErrorKind::Transient,
    }
}

pub fn sanitize_error_detail(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "provider request failed".to_string();
    }
    let truncated: String = trimmed.chars().take(256).collect();
    truncated.replace(['\r', '\n'], " ")
}

pub fn parse_retry_after_seconds(headers: &BTreeMap<String, String>) -> Option<u64> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, v)| v.trim().parse::<u64>().ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
}

impl HttpMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: BTreeMap::new(),
            body: None,
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }

    pub fn with_bearer_auth(self, token: &str) -> Self {
        self.with_header("authorization", format!("Bearer {token}"))
    }

    pub fn with_json_body<T: Serialize>(
        mut self,
        provider: &'static str,
        payload: &T,
    ) -> Result<Self, IntegrationError> {
        let bytes = serde_json::to_vec(payload).map_err(|e| {
            IntegrationError::new(
                provider,
                IntegrationErrorKind::Validation,
                None,
                format!("failed to serialize request body: {e}"),
            )
        })?;
        self.headers
            .insert("content-type".to_string(), "application/json".to_string());
        self.body = Some(bytes);
        Ok(self)
    }

    pub fn with_form_body(mut self, params: &[(&str, String)]) -> Self {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in params {
            serializer.append_pair(k, v);
        }
        self.headers.insert(
            "content-type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        );
        self.body = Some(serializer.finish().into_bytes());
        self
    }

    pub fn with_raw_body(mut self, content_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.headers
            .insert("content-type".to_string(), content_type.into());
        self.body = Some(bytes);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json_ok(body: serde_json::Value) -> Self {
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_string(), "application/json".to_string());
        Self {
            status: 200,
            headers,
            body: serde_json::to_vec(&body).expect("json value serializes"),
        }
    }

    pub fn status_json(status: u16, body: serde_json::Value) -> Self {
        let mut headers = BTreeMap::new();
        headers.insert("content-type".to_string(), "application/json".to_string());
        Self {
            status,
            headers,
            body: serde_json::to_vec(&body).expect("json value serializes"),
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn parse_json<T: for<'de> Deserialize<'de>>(
        &self,
        provider: &'static str,
    ) -> Result<T, IntegrationError> {
        serde_json::from_slice(&self.body).map_err(|e| {
            IntegrationError::new(
                provider,
                IntegrationErrorKind::Permanent,
                Some(self.status),
                format!("invalid provider JSON response: {e}"),
            )
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait HttpTransport: Send + Sync {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, IntegrationError>>;
}

/// Production HTTP transport backed by reqwest with redirects disabled and bounded body reads.
#[derive(Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
    max_response_bytes: usize,
}

impl ReqwestTransport {
    pub fn new(max_response_bytes: usize) -> Result<Self, IntegrationError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                IntegrationError::new(
                    "http",
                    IntegrationErrorKind::Transient,
                    None,
                    format!("failed to construct HTTP client: {e}"),
                )
            })?;
        Ok(Self {
            client,
            max_response_bytes,
        })
    }
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_RESPONSE_BYTES).expect("default reqwest client builds")
    }
}

impl HttpTransport for ReqwestTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, IntegrationError>> {
        Box::pin(async move {
            let method = match request.method {
                HttpMethod::Get => reqwest::Method::GET,
                HttpMethod::Post => reqwest::Method::POST,
                HttpMethod::Put => reqwest::Method::PUT,
                HttpMethod::Patch => reqwest::Method::PATCH,
                HttpMethod::Delete => reqwest::Method::DELETE,
                HttpMethod::Head => reqwest::Method::HEAD,
            };
            let mut builder = self.client.request(method, &request.url);
            for (k, v) in &request.headers {
                builder = builder.header(k, v);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let resp = builder.send().await.map_err(|e| {
                IntegrationError::new(
                    "http",
                    IntegrationErrorKind::Transient,
                    None,
                    format!("network transport error: {e}"),
                )
            })?;
            let status = resp.status().as_u16();
            let mut headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                if let Ok(val) = v.to_str() {
                    headers.insert(k.as_str().to_ascii_lowercase(), val.to_string());
                }
            }
            let bytes = resp.bytes().await.map_err(|e| {
                IntegrationError::new(
                    "http",
                    IntegrationErrorKind::Transient,
                    Some(status),
                    format!("failed reading response body: {e}"),
                )
            })?;
            if bytes.len() > self.max_response_bytes {
                return Err(IntegrationError::new(
                    "http",
                    IntegrationErrorKind::Permanent,
                    Some(status),
                    format!(
                        "provider response exceeded max byte limit ({} > {})",
                        bytes.len(),
                        self.max_response_bytes
                    ),
                ));
            }
            Ok(HttpResponse {
                status,
                headers,
                body: bytes.to_vec(),
            })
        })
    }
}

/// Deterministic offline transport for unit tests (zero live network calls).
#[derive(Clone, Default)]
pub struct MockTransport {
    responses: Arc<Mutex<Vec<Result<HttpResponse, IntegrationError>>>>,
    requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl MockTransport {
    pub fn new(responses: Vec<Result<HttpResponse, IntegrationError>>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses)),
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn with_ok(responses: Vec<HttpResponse>) -> Self {
        Self::new(responses.into_iter().map(Ok).collect())
    }

    pub fn recorded_requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl HttpTransport for MockTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, IntegrationError>> {
        self.requests.lock().expect("lock").push(request);
        let mut queue = self.responses.lock().expect("lock");
        let next = if queue.is_empty() {
            Err(IntegrationError::new(
                "mock",
                IntegrationErrorKind::Permanent,
                None,
                "MockTransport queue exhausted",
            ))
        } else {
            queue.remove(0)
        };
        Box::pin(async move { next })
    }
}

/// Validates an external HTTPS origin and blocks private/loopback/link-local SSRF targets.
pub fn validate_public_https_origin(
    provider: &'static str,
    raw: &str,
) -> Result<String, IntegrationError> {
    validate_origin(provider, raw, false)
}

/// Validates a self-hosted HTTP/HTTPS origin (for local/LAN self-hosted services like Listmonk).
pub fn validate_self_hosted_origin(
    provider: &'static str,
    raw: &str,
    allow_insecure_http: bool,
) -> Result<String, IntegrationError> {
    let parsed = Url::parse(raw.trim()).map_err(|_| {
        IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "invalid base URL",
        )
    })?;
    let scheme = parsed.scheme();
    if scheme != "https" && !(allow_insecure_http && scheme == "http") {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "base URL must use HTTPS",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "base URL must not embed credentials",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "base URL must not include query or fragment",
        ));
    }
    if parsed.host_str().is_none() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "base URL must include a host",
        ));
    }
    let path = parsed.path().trim_end_matches('/');
    let mut origin = parsed.origin().ascii_serialization();
    if !path.is_empty() && path != "/" {
        origin.push_str(path);
    }
    Ok(origin)
}

fn validate_origin(
    provider: &'static str,
    raw: &str,
    allow_path: bool,
) -> Result<String, IntegrationError> {
    let parsed = Url::parse(raw.trim()).map_err(|_| {
        IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "invalid instance URL",
        )
    })?;
    if parsed.scheme() != "https" {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL must use https",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL must not include credentials",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL must not include query or fragment",
        ));
    }
    if !allow_path && parsed.path() != "/" && !parsed.path().is_empty() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL must not include a path prefix",
        ));
    }
    let host = parsed.host_str().ok_or_else(|| {
        IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL missing host",
        )
    })?;
    if is_non_public_host(host) {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::PreflightBlocked,
            Some(422),
            "instance URL host must be a public address",
        ));
    }
    Ok(parsed.origin().ascii_serialization())
}

pub fn is_non_public_host(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return true;
    }
    let stripped = lower
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&lower);
    if let Ok(ip) = stripped.parse::<IpAddr>() {
        return is_non_public_ip(ip);
    }
    false
}

fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_non_public_ipv4(v4),
        IpAddr::V6(v6) => is_non_public_ipv6(v6),
    }
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT 100.64.0.0/10
        || (o[0] >= 224) // multicast / reserved
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_non_public_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg0 & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (seg0 & 0xffc0) == 0xfe80 // link-local fe80::/10
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let signing_key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::sign(&signing_key, data).as_ref().to_vec()
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex_encode(&hasher.finalize())
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn hex_decode(input: &str) -> Option<Vec<u8>> {
    let s = input.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for &[hi_b, lo_b] in s.as_bytes().as_chunks::<2>().0 {
        let hi = hex_nibble(hi_b)?;
        let lo = hex_nibble(lo_b)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn require_non_empty(
    provider: &'static str,
    field: &str,
    value: &str,
) -> Result<String, IntegrationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(IntegrationError::new(
            provider,
            IntegrationErrorKind::Validation,
            None,
            format!("{field} must not be empty"),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn build_multipart_file_body(
    boundary: &str,
    field_name: &str,
    filename: &str,
    content_type: &str,
    bytes: &[u8],
    extra_fields: &[(&str, &str)],
) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, v) in extra_fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}
