//! Pure checks for the configured WordPress host. The caller must resolve
//! the name, constrain its transport to the checked addresses and check each
//! redirect separately. This library performs no DNS or HTTP requests.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

#[derive(Debug, Eq, PartialEq)]
pub enum Rejection {
    InvalidUrl,
    StandardHttpsRequired,
    PrivateHost,
    UnavailableAddress,
}

/// Only the host survives parsing. Paths, query strings and fragments
/// cannot influence host policy or be reflected in error messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteHost {
    Domain(String),
    Literal(IpAddr),
}

impl SiteHost {
    pub fn parse(input: &str) -> Result<Self, Rejection> {
        let parsed = Url::parse(input).map_err(|_| Rejection::InvalidUrl)?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.port().is_some()
        {
            return Err(Rejection::StandardHttpsRequired);
        }
        // The URL parser repairs inputs such as https:host and strips
        // empty credentials. Require a literal authority for a site.
        let (_, rest) = input
            .trim()
            .split_once("://")
            .ok_or(Rejection::InvalidUrl)?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty()
            || authority.contains(['\\', '@'])
            || authority.chars().any(char::is_control)
        {
            return Err(Rejection::InvalidUrl);
        }
        let host = match parsed.host().ok_or(Rejection::InvalidUrl)? {
            Host::Domain(value) => {
                let name = value.strip_suffix('.').unwrap_or(value);
                if name.is_empty()
                    || name.len() > 253
                    || name.split('.').any(|label| {
                        label.is_empty()
                            || label.len() > 63
                            || label.starts_with('-')
                            || label.ends_with('-')
                            || !label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return Err(Rejection::InvalidUrl);
                }
                if !name.contains('.')
                    || name.ends_with(".localhost")
                    || name.ends_with(".local")
                    || name.ends_with(".internal")
                {
                    return Err(Rejection::PrivateHost);
                }
                return Ok(Self::Domain(name.into()));
            }
            Host::Ipv4(ip) => IpAddr::V4(ip),
            Host::Ipv6(ip) => IpAddr::V6(ip),
        };
        if !site_address(host) {
            return Err(Rejection::PrivateHost);
        }
        Ok(Self::Literal(host))
    }

    /// Reject the entire answer set if even one destination is out of scope.
    pub fn check_answers(&self, addresses: &[IpAddr]) -> Result<(), Rejection> {
        let exact = match self {
            Self::Domain(_) => true,
            Self::Literal(ip) => addresses == [*ip],
        };
        if exact && !addresses.is_empty() && addresses.iter().copied().all(site_address) {
            Ok(())
        } else {
            Err(Rejection::UnavailableAddress)
        }
    }
}

// Conservative address policy for ordinary public HTTPS sites. Exclude
// special-purpose allocations, including transition and translation ranges.
// References in README.md.
fn site_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => v6(ip),
    }
}

fn v4(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0, 0 | 2, _]
            | [192, 31, 196, _]
            | [192, 52, 193, _]
            | [192, 88, 99, _]
            | [192, 168, ..]
            | [192, 175, 48, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn v6(ip: Ipv6Addr) -> bool {
    let [first, second, third, ..] = ip.segments();
    (0x2000..=0x3fff).contains(&first)
        && !matches!(
            (first, second, third),
            (0x2001, 0..=0x1ff | 0xdb8, _)
                | (0x2002, _, _)
                | (0x2620, 0x4f, 0x8000)
                | (0x3fff, 0..=0xfff, _)
        )
}
