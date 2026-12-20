use crate::Error;
use serde_json::{Value, json};
use url::{Host as Address, Url};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Exposure {
    #[default]
    PublicHttps,
    LocalDevelopment,
}

/// All three fields are operator settings. Never read these from a request's
/// authority, forwarding headers, return URL, or proposed remote account.
#[derive(Default, Clone, Copy)]
pub struct Settings<'a> {
    pub instance_id: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub authorization_endpoint: Option<&'a str>,
}

pub struct Host {
    instance_id: String,
    discovery: Value,
}

fn text(value: &str, max: usize) -> Result<&str, Error> {
    if value.is_empty()
        || value.encode_utf16().count() > max
        || value.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}') != value
    {
        return Err(Error::Configuration);
    }
    Ok(value)
}

// Match the public-address exceptions of the existing integration contract.
// This evaluates configured URL hosts. It is not an outbound network policy.
fn public(address: Address<&str>) -> bool {
    match address {
        Address::Domain(value) => {
            let name = value.strip_suffix('.').unwrap_or(value);
            name.contains('.') && !name.ends_with(".localhost") && !name.ends_with(".local")
        }
        Address::Ipv4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        Address::Ipv6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

fn endpoint(value: &str, exposure: Exposure) -> Result<Url, Error> {
    let url = Url::parse(text(value, 2048)?).map_err(|_| Error::Configuration)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || (exposure == Exposure::PublicHttps
            && (url.scheme() != "https" || !public(url.host().ok_or(Error::Configuration)?)))
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

impl Host {
    /// Absence disables the host. A partial configuration is an error.
    pub fn configure(
        service: &str,
        settings: Settings<'_>,
        exposure: Exposure,
    ) -> Result<Option<Self>, Error> {
        let present = |s: &&str| !s.is_empty();
        let (id, origin, auth) = match (
            settings.instance_id.filter(present),
            settings.origin.filter(present),
            settings.authorization_endpoint.filter(present),
        ) {
            (None, None, None) => return Ok(None),
            (Some(i), Some(o), Some(a)) => (text(i, 200)?, o, a),
            _ => return Err(Error::Configuration),
        };
        let canonical = endpoint(origin, exposure)?;
        if canonical.path() != "/" || canonical.query().is_some() {
            return Err(Error::Configuration);
        }
        let api = endpoint(&format!("{origin}/ubeeq/v1"), exposure)?;
        if api.origin() != canonical.origin() || api.query().is_some() {
            return Err(Error::Configuration);
        }
        let auth = endpoint(auth, exposure)?;
        let service = text(service, 200)?;
        Ok(Some(Self {
            instance_id: id.to_owned(),
            discovery: json!({
                "instanceId":id,"canonicalOrigin":canonical.origin().ascii_serialization(),
                "apiBaseUrl":format!("{}/",api.as_str()),"authorizationEndpoint":auth.as_str(),
                "protocolVersions":["1.0"],"service":service,"capabilities":["inventory.read"],
                "extensions":{"authentication":"existing-session-bearer","inventory":"work-metadata-v1"}
            }),
        }))
    }

    pub fn discovery(&self) -> &Value {
        &self.discovery
    }
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }
}
