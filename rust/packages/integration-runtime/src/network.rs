use crate::ports::OutboundHttpPort;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use ubeeq_integration_contracts::{
    AuthorizedHttpPort, BoxFuture, ProviderHttpRequest, ProviderHttpResponse, TransportError,
};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedHostPolicy {
    pub allowed_hosts: Vec<String>,
    pub allow_http_local_test: bool,
    pub allowed_test_ports: Vec<u16>,
}

impl AllowedHostPolicy {
    pub fn https_exact(hosts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allowed_hosts: hosts.into_iter().map(Into::into).collect(),
            allow_http_local_test: false,
            allowed_test_ports: Vec::new(),
        }
    }

    pub fn host_matches(&self, host: &str) -> bool {
        let lower_host = host.to_ascii_lowercase();
        for pattern in &self.allowed_hosts {
            let pat = pattern.to_ascii_lowercase();
            if let Some(suffix) = pat.strip_prefix('.') {
                if lower_host == suffix || lower_host.ends_with(&pat) {
                    return true;
                }
            } else if lower_host == pat {
                return true;
            }
        }
        false
    }
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // 100.64.0.0/10 (CGNAT)
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        // 0.0.0.0/8
        || octets[0] == 0
}

fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(v4);
    }
    let segs = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique local fc00::/7
        || (segs[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (segs[0] & 0xffc0) == 0xfe80
}

pub fn validate_outbound_url(
    raw_url: &str,
    policy: &AllowedHostPolicy,
) -> Result<Url, TransportError> {
    let parsed = Url::parse(raw_url).map_err(|e| TransportError::PolicyRejected {
        code: "INVALID_URL".to_string(),
        message: format!("Malformed outbound URL: {e}"),
    })?;

    match parsed.scheme() {
        "https" => {}
        "http" if policy.allow_http_local_test => {}
        scheme => {
            return Err(TransportError::PolicyRejected {
                code: "INSECURE_SCHEME_FORBIDDEN".to_string(),
                message: format!("Outbound scheme '{scheme}' is not permitted"),
            });
        }
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TransportError::PolicyRejected {
            code: "URL_USERINFO_FORBIDDEN".to_string(),
            message: "Outbound URLs must not contain userinfo".to_string(),
        });
    }

    if parsed.fragment().is_some() {
        return Err(TransportError::PolicyRejected {
            code: "URL_FRAGMENT_FORBIDDEN".to_string(),
            message: "Outbound URLs must not contain fragments".to_string(),
        });
    }

    if let Some(port) = parsed.port()
        && !(policy.allow_http_local_test && policy.allowed_test_ports.contains(&port))
    {
        return Err(TransportError::PolicyRejected {
            code: "URL_NON_DEFAULT_PORT_FORBIDDEN".to_string(),
            message: format!("Explicit port {port} is not permitted"),
        });
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| TransportError::PolicyRejected {
            code: "URL_HOST_MISSING".to_string(),
            message: "Outbound URL must have a host".to_string(),
        })?;

    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = trimmed.parse::<IpAddr>()
        && is_forbidden_ip(ip)
    {
        return Err(TransportError::PolicyRejected {
            code: "SSRF_IP_FORBIDDEN".to_string(),
            message: format!("IP address host '{host}' is blocked by SSRF policy"),
        });
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Err(TransportError::PolicyRejected {
            code: "SSRF_LOCALHOST_FORBIDDEN".to_string(),
            message: "Localhost destinations are blocked by SSRF policy".to_string(),
        });
    }

    if !policy.host_matches(host) {
        return Err(TransportError::PolicyRejected {
            code: "HOST_NOT_ALLOWLISTED".to_string(),
            message: format!("Host '{host}' is not in the provider allowlist"),
        });
    }

    Ok(parsed)
}

/// Runtime-owned `AuthorizedHttpPort` enforcement bridge.
///
/// Validates URLs against `AllowedHostPolicy`, strips cross-origin credentials, disables
/// redirects, enforces `max_response_bytes`, and injects resolved connection auth only for
/// allowlisted hosts.
pub struct AuthorizedHttpBridge {
    pub outbound: Arc<dyn OutboundHttpPort>,
    pub policy: AllowedHostPolicy,
    pub authorization_header: Option<String>,
}

impl AuthorizedHttpBridge {
    pub fn new(
        outbound: Arc<dyn OutboundHttpPort>,
        policy: AllowedHostPolicy,
        authorization_header: Option<String>,
    ) -> Self {
        Self {
            outbound,
            policy,
            authorization_header,
        }
    }
}

impl AuthorizedHttpPort for AuthorizedHttpBridge {
    fn execute<'a>(
        &'a self,
        mut request: ProviderHttpRequest,
    ) -> BoxFuture<'a, Result<ProviderHttpResponse, TransportError>> {
        Box::pin(async move {
            validate_outbound_url(&request.url, &self.policy)?;

            if request.follow_redirects {
                return Err(TransportError::PolicyRejected {
                    code: "REDIRECTS_FORBIDDEN".to_string(),
                    message: "Adapters may not enable follow_redirects".to_string(),
                });
            }
            request.follow_redirects = false;

            // Never allow adapter-supplied raw Authorization headers to escape across origins;
            // inject runtime-held authorization only when attach_connection_auth is true.
            request
                .headers
                .retain(|k, _| !k.eq_ignore_ascii_case("authorization"));
            if request.attach_connection_auth
                && let Some(auth) = &self.authorization_header
            {
                request
                    .headers
                    .insert("authorization".to_string(), auth.clone());
            }

            let max_bytes = request.max_response_bytes;
            let resp = self.outbound.send(request).await?;
            if (300..400).contains(&resp.status) {
                let location = resp
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                    .map(|(_, v)| v.clone());
                return Err(TransportError::RedirectBlocked {
                    status: resp.status,
                    location,
                });
            }
            if resp.body.len() > max_bytes {
                return Err(TransportError::ResponseTooLarge { max_bytes });
            }
            Ok(resp)
        })
    }
}
