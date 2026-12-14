//! Public readback. The host supplies an egress-policy-enforcing transport
//! that pins approved DNS answers and never follows redirects or sends auth.
use crate::Error;
use reqwest::Url;
use std::collections::BTreeMap;

pub trait PublicReader: Sync {
    /// GET at most 1024 bytes with no-cache and a ten-second timeout.
    fn marker(&self, url: &Url) -> impl Future<Output = Result<(u16, Vec<u8>), Error>> + Send;
    /// GET at most 8 MiB using the same egress policy as marker reads.
    /// Readers without byte support cannot confirm content-verified releases.
    fn content(
        &self,
        _url: &Url,
    ) -> impl Future<Output = Result<(u16, String, Vec<u8>), Error>> + Send {
        std::future::ready(Err(Error::InvalidResponse))
    }
    /// HEAD with no-cache and a ten-second timeout. Returns status and MIME.
    fn head(&self, url: &Url) -> impl Future<Output = Result<(u16, String), Error>> + Send;
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub locations: Vec<String>,
    pub reasons: Vec<&'static str>,
}
impl Evidence {
    pub fn confirmed(&self) -> bool {
        !self.locations.is_empty() && self.reasons.is_empty()
    }
}

pub(crate) fn base(s: &str) -> Result<Url, Error> {
    let url = Url::parse(s).map_err(|_| Error::InvalidTarget)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().ends_with('/')
    {
        return Err(Error::InvalidTarget);
    }
    Ok(url)
}

pub(crate) fn safe_path(s: &str) -> bool {
    !s.contains(['\\', '?', '#', '%'])
        && !s.chars().any(char::is_control)
        && s.split('/').all(|v| !matches!(v, "" | "." | ".."))
}

pub(crate) fn mime(path: &str) -> &'static str {
    if path.ends_with('/') || path.is_empty() {
        return "text/html";
    }
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "txt" => "text/plain",
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

pub async fn verify(
    reader: &impl PublicReader,
    public_url: &str,
    marker: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Evidence, Error> {
    verify_samples(reader, public_url, marker, files, false).await
}

pub(crate) async fn verify_samples(
    reader: &impl PublicReader,
    public_url: &str,
    marker: &str,
    files: &BTreeMap<String, Vec<u8>>,
    check_contents: bool,
) -> Result<Evidence, Error> {
    let base = base(public_url)?;
    if marker.len() != 64
        || !marker.bytes().all(|c| c.is_ascii_hexdigit())
        || !files.contains_key("index.html")
        || !files.keys().all(|s| safe_path(s))
    {
        return Err(Error::InvalidArtifact);
    }
    let resolve = |path: &str| {
        base.join(path)
            .ok()
            .filter(|u| {
                u.origin() == base.origin()
                    && u.path().starts_with(base.path())
                    && u.username().is_empty()
                    && u.password().is_none()
            })
            .ok_or(Error::InvalidTarget)
    };
    let mut evidence = Evidence::default();
    let url = resolve("ubeeq-release.json")?;
    let mut pending = || {
        evidence.reasons.push("public_probe_pending");
    };
    let Ok((status, body)) = reader.marker(&url).await else {
        pending();
        return Ok(evidence);
    };
    evidence.locations.push(url.into());
    if status != 200
        || body.len() > 1024
        || !serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|v| v["release"] == marker)
    {
        pending();
        return Ok(evidence);
    }
    let mut paths = vec![""];
    paths.extend(
        files
            .keys()
            .find(|k| k.ends_with("/index.html"))
            .map(|s| s.trim_end_matches("index.html")),
    );
    paths.extend(
        files
            .keys()
            .find(|k| k.starts_with("assets/") && k.ends_with(".css"))
            .map(String::as_str),
    );
    paths.extend(
        files
            .keys()
            .find(|k| k.starts_with("assets/") && !k.ends_with(".css") && !k.ends_with(".js"))
            .map(String::as_str),
    );
    if files.contains_key("assets/gallery-viewer.js") {
        paths.push("assets/gallery-viewer.js");
    }
    let missing = format!("ubeeq-missing-{}/", &marker[..16]);
    paths.push(&missing);
    for path in paths {
        let url = resolve(path)?;
        let response = if check_contents && path != missing {
            let file = if path.is_empty() || path.ends_with('/') {
                format!("{path}index.html")
            } else {
                path.to_owned()
            };
            reader.content(&url).await.map(|(status, mime, body)| {
                if status == 200
                    && (body.len() > 8 * 1024 * 1024 || files.get(&file) != Some(&body))
                {
                    evidence.reasons.push("file_hash_mismatch");
                }
                (status, mime)
            })
        } else {
            reader.head(&url).await
        };
        let Ok((status, content_type)) = response else {
            evidence.reasons.push("public_probe_pending");
            break;
        };
        evidence.locations.push(url.into());
        if path == missing {
            if status != 404 {
                evidence.reasons.push("404_behavior_mismatch");
            }
        } else {
            let actual = content_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if status != 200
                || !(actual == mime(path)
                    || (path.ends_with(".js") && actual == "application/javascript"))
            {
                evidence.reasons.push("path_or_content_type_mismatch");
            }
        }
    }
    Ok(evidence)
}

/// Host policy must check the URL and DNS results, including tenant network
/// restrictions, and return one approved address for this request only.
pub trait AuthorizeAddress: Sync {
    fn authorize(&self, url: &Url) -> impl Future<Output = Result<std::net::IpAddr, Error>> + Send;
}

/// Credential-free public requests. Each request pins the policy decision and
/// leaves the original hostname in place for certificate and Host checks.
pub struct PublicHttp<A>(pub A);
impl<A: AuthorizeAddress> PublicHttp<A> {
    async fn request(
        &self,
        url: &Url,
        method: reqwest::Method,
    ) -> Result<reqwest::Response, Error> {
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_some()
        {
            return Err(Error::InvalidTarget);
        }
        let host = url.domain().ok_or(Error::InvalidTarget)?;
        let ip = self.0.authorize(url).await?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .resolve(
                host,
                (ip, url.port_or_known_default().ok_or(Error::InvalidTarget)?).into(),
            )
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Rejected)?;
        client
            .request(method, url.clone())
            .header("cache-control", "no-cache")
            .send()
            .await
            .map_err(|_| Error::Unknown)
    }
}
impl<A: AuthorizeAddress> PublicReader for PublicHttp<A> {
    async fn marker(&self, url: &Url) -> Result<(u16, Vec<u8>), Error> {
        let mut r = self.request(url, reqwest::Method::GET).await?;
        if r.status().as_u16() != 200 {
            return Ok((r.status().as_u16(), Vec::new()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(|_| Error::Unknown)? {
            if bytes.len() + chunk.len() > 1024 {
                return Err(Error::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((r.status().as_u16(), bytes))
    }
    async fn content(&self, url: &Url) -> Result<(u16, String, Vec<u8>), Error> {
        let mut response = self.request(url, reqwest::Method::GET).await?;
        let status = response.status().as_u16();
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let mut bytes = Vec::new();
        if status == 200 {
            while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unknown)? {
                if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                    return Err(Error::InvalidResponse);
                }
                bytes.extend_from_slice(&chunk);
            }
        }
        Ok((status, mime, bytes))
    }
    async fn head(&self, url: &Url) -> Result<(u16, String), Error> {
        let r = self.request(url, reqwest::Method::HEAD).await?;
        Ok((
            r.status().as_u16(),
            r.headers()
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("")
                .into(),
        ))
    }
}

/// Verify removal independently of the provider's control-plane response.
pub async fn verify_removed(
    reader: &impl PublicReader,
    public_url: &str,
) -> Result<Evidence, Error> {
    let url = base(public_url)?
        .join("ubeeq-release.json")
        .map_err(|_| Error::InvalidTarget)?;
    let mut evidence = Evidence::default();
    match reader.marker(&url).await {
        Ok((status, _)) => {
            evidence.locations.push(url.to_string());
            if !matches!(status, 404 | 410) {
                evidence.reasons.push("serving_still_enabled");
            }
        }
        Err(_) => evidence.reasons.push("public_probe_pending"),
    }
    Ok(evidence)
}
