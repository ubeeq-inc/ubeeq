use ring::hmac;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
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

/// HTTP transport with bounded reads, deadlines, and DNS-enforced public egress.
/// A self-hosted exception is configured once by the host, never by request input.
#[derive(Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
    max_response_bytes: usize,
    self_hosted_origin: Option<String>,
}

#[derive(Debug)]
struct PublicDns;

fn public_addresses(addresses: Vec<std::net::SocketAddr>) -> std::io::Result<reqwest::dns::Addrs> {
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|address| is_non_public_ip(address.ip()))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "non-public DNS target",
        ));
    }
    Ok(Box::new(addresses.into_iter()))
}

impl reqwest::dns::Resolve for PublicDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            public_addresses(addresses).map_err(Into::into)
        })
    }
}

impl ReqwestTransport {
    pub fn new(max_response_bytes: usize) -> Result<Self, IntegrationError> {
        Self::build(max_response_bytes, std::time::Duration::from_secs(30), None)
    }

    pub fn with_deadline(
        max_response_bytes: usize,
        deadline: std::time::Duration,
    ) -> Result<Self, IntegrationError> {
        Self::build(max_response_bytes, deadline, None)
    }

    /// Host-authorized LAN/private service. Requests must remain on this exact origin;
    /// redirects, proxies, embedded credentials, and cross-origin requests are rejected.
    pub fn for_self_hosted(
        max_response_bytes: usize,
        deadline: std::time::Duration,
        origin: &str,
        allow_insecure_http: bool,
    ) -> Result<Self, IntegrationError> {
        let validated = validate_self_hosted_origin("http", origin, allow_insecure_http)?;
        let url = Url::parse(&validated).expect("validated origin");
        if url.path() != "/" {
            return Err(transport_error(
                IntegrationErrorKind::Validation,
                None,
                "self-hosted transport requires an origin without a path",
            ));
        }
        Self::build(
            max_response_bytes,
            deadline,
            Some(url.origin().ascii_serialization()),
        )
    }

    fn build(
        max_response_bytes: usize,
        deadline: std::time::Duration,
        self_hosted_origin: Option<String>,
    ) -> Result<Self, IntegrationError> {
        if max_response_bytes == 0
            || deadline.is_zero()
            || deadline > std::time::Duration::from_secs(120)
        {
            return Err(transport_error(
                IntegrationErrorKind::Validation,
                None,
                "positive byte limit and deadline up to 120 seconds required",
            ));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(deadline)
            .connect_timeout(deadline.min(std::time::Duration::from_secs(5)));
        if self_hosted_origin.is_none() {
            builder = builder.dns_resolver(Arc::new(PublicDns));
        }
        let client = builder.build().map_err(|_| {
            transport_error(
                IntegrationErrorKind::Permanent,
                None,
                "failed to construct HTTP client",
            )
        })?;
        Ok(Self {
            client,
            max_response_bytes,
            self_hosted_origin,
        })
    }
}

fn transport_error(
    kind: IntegrationErrorKind,
    status: Option<u16>,
    message: &str,
) -> IntegrationError {
    // Do not copy URLs, query strings, credentials, or untrusted provider bodies into errors.
    IntegrationError::new("http", kind, status, message)
}

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_RESPONSE_BYTES).expect("default reqwest client builds")
    }
}

impl HttpTransport for ReqwestTransport {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, IntegrationError>> {
        Box::pin(async move {
            let url = Url::parse(&request.url).map_err(|_| {
                transport_error(
                    IntegrationErrorKind::PreflightBlocked,
                    None,
                    "invalid request URL",
                )
            })?;
            let allowed = if let Some(origin) = &self.self_hosted_origin {
                url.origin().ascii_serialization() == *origin
            } else {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|host| !is_non_public_host(host))
            };
            if !allowed
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err(transport_error(
                    IntegrationErrorKind::PreflightBlocked,
                    None,
                    "request origin is not permitted",
                ));
            }
            let mutating = !matches!(request.method, HttpMethod::Get | HttpMethod::Head);
            let uncertain = if mutating {
                IntegrationErrorKind::AmbiguousSubmission
            } else {
                IntegrationErrorKind::Transient
            };
            let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
                .expect("known method");
            let mut builder = self.client.request(method, url);
            for (k, v) in &request.headers {
                builder = builder.header(k, v);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let mut resp = builder.send().await.map_err(|error| {
                let kind = if error.is_builder() {
                    IntegrationErrorKind::Validation
                } else if error.is_connect() {
                    IntegrationErrorKind::Transient
                } else {
                    uncertain
                };
                transport_error(
                    kind,
                    None,
                    "HTTP request failed; reconcile ambiguous writes before retrying",
                )
            })?;
            let status = resp.status().as_u16();
            let mut headers = BTreeMap::new();
            for (k, v) in resp.headers() {
                if let Ok(val) = v.to_str() {
                    headers.insert(k.as_str().to_ascii_lowercase(), val.to_string());
                }
            }
            if mutating && (status >= 500 || status == 408) {
                return Err(transport_error(
                    uncertain,
                    Some(status),
                    "provider returned an uncertain write outcome; reconcile before retrying",
                )
                .with_retry_after(parse_retry_after_seconds(&headers)));
            }
            let oversized = || {
                transport_error(
                    if mutating {
                        uncertain
                    } else {
                        IntegrationErrorKind::Permanent
                    },
                    Some(status),
                    "provider response exceeded the configured byte limit",
                )
            };
            if resp
                .content_length()
                .is_some_and(|length| length > self.max_response_bytes as u64)
            {
                return Err(oversized());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|_| {
                transport_error(
                    uncertain,
                    Some(status),
                    "response body incomplete; reconcile ambiguous writes before retrying",
                )
            })? {
                if chunk.len() > self.max_response_bytes.saturating_sub(bytes.len()) {
                    return Err(oversized());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(HttpResponse {
                status,
                headers,
                body: bytes,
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
        || o[0] == 0
        || (o[0] == 198 && (18..=19).contains(&o[1]))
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
        || (seg0 & 0xe000) != 0x2000 // only global unicast
        || (seg0 == 0x2001 && ip.segments()[1] <= 0x01ff) // special-purpose ranges
        || (seg0 == 0x2001 && ip.segments()[1] == 0x0db8) // documentation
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

#[cfg(test)]
mod dns_tests {
    use super::*;
    #[test]
    fn rejects_empty_private_and_mixed_dns_answers() {
        assert!(public_addresses(vec![]).is_err());
        for address in [
            "127.0.0.1:443",
            "10.0.0.1:443",
            "169.254.169.254:443",
            "[::ffff:127.0.0.1]:443",
            "[2001:db8::1]:443",
        ] {
            assert!(
                public_addresses(vec![
                    "8.8.8.8:443".parse().unwrap(),
                    address.parse().unwrap()
                ])
                .is_err()
            );
        }
        assert_eq!(
            public_addresses(vec!["8.8.8.8:443".parse().unwrap()])
                .unwrap()
                .count(),
            1
        );
    }
}
