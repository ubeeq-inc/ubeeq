//! Managed website publishing over private S3 and CloudFront KeyValueStore.
//! Profile-specific credentials, infrastructure inspection and durable execution
//! authority are supplied by the installation.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Identity,
    Infrastructure,
    Drift,
    Suspended,
    Artifact,
    Fenced,
    Unknown,
}
pub type Result<T> = std::result::Result<T, Error>;

pub struct Target<'a> {
    pub workspace: &'a str,
    pub id: &'a str,
    pub account: &'a str,
    pub site: &'a str,
    pub owner: &'a str,
    pub public_url: &'a str,
    pub base_path: &'a str,
    pub active_generation: u64,
    pub active_release: Option<&'a str>,
}
pub struct Profile<'a> {
    pub account: &'a str,
    pub url_template: &'a str,
}
pub struct Release<'a> {
    pub digest: &'a str,
    pub files: &'a BTreeMap<String, Vec<u8>>,
}
/// The storage implementation is bound to the installation's exact bucket,
/// distribution and key value store. No destination comes from a user request.
pub trait Store: Sync {
    fn account(&self) -> &str;
    /// Verify private origin, origin access control, hostname and live functions.
    fn inspect(&self, hostname: &str, embedding: bool) -> impl Future<Output = Result<()>> + Send;
    /// Return base64 SHA-256 and Content-Length. Only a confirmed 404 is absent.
    fn head(&self, key: &str) -> impl Future<Output = Result<Option<(String, u64)>>> + Send;
    /// Conditional creation (If-None-Match *) with immutable one-year caching.
    /// A precondition conflict must continue through readback.
    fn create(
        &self,
        key: &str,
        bytes: &[u8],
        mime: &str,
        checksum: &str,
    ) -> impl Future<Output = Result<()>> + Send;
    fn version(&self) -> impl Future<Output = Result<String>> + Send;
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Value>>> + Send;
    /// Atomically update at most 50 keys with If-Match. Never retry with another version.
    fn update(
        &self,
        version: &str,
        values: &[(String, String)],
    ) -> impl Future<Output = Result<()>> + Send;
}
pub trait Journal: Sync {
    /// Check the current generation, lease, tenant, target, digest and permission.
    fn guard(&self) -> impl Future<Output = Result<()>> + Send;
    /// Reserve this generation's sole activation before the first public effect.
    fn arm(&self, generation: u64, release: &str) -> impl Future<Output = Result<()>> + Send;
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn shared(path: &str) -> bool {
    path.strip_prefix("assets/")
        .and_then(|p| p.split_once('.'))
        .is_some_and(|(name, ext)| {
            digest(name)
                && !ext.is_empty()
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "json" => "application/json",
        "xml" => "application/xml",
        "txt" => "text/plain",
        "jpg" | "jpeg" => "image/jpeg",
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
fn ancestors(bytes: Option<&Vec<u8>>) -> Result<String> {
    let Some(bytes) = bytes else {
        return Ok("'none'".into());
    };
    let v: Value = serde_json::from_slice(bytes).map_err(|_| Error::Artifact)?;
    match v["mode"].as_str() {
        Some("any") => return Ok("*".into()),
        Some("disabled") => return Ok("'none'".into()),
        Some("selected") => {}
        _ => return Err(Error::Artifact),
    }
    let origins = v["origins"]
        .as_array()
        .filter(|v| (1..=10).contains(&v.len()))
        .ok_or(Error::Artifact)?;
    let mut values = BTreeSet::new();
    for origin in origins {
        let raw = origin.as_str().ok_or(Error::Artifact)?;
        if raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || ";,*'\"<>".contains(c))
        {
            return Err(Error::Artifact);
        }
        let url = Url::parse(raw).map_err(|_| Error::Artifact)?;
        let host = url.host_str().ok_or(Error::Artifact)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || host.starts_with(['-', '.'])
            || host.ends_with(['-', '.'])
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        {
            return Err(Error::Artifact);
        }
        values.insert(url.origin().ascii_serialization());
    }
    let text = values.into_iter().collect::<Vec<_>>().join(" ");
    if text.len() > 650 {
        return Err(Error::Artifact);
    }
    Ok(text)
}

impl Target<'_> {
    fn hostname(&self, profile: &Profile<'_>) -> Result<String> {
        let namespace =
            serde_json::to_vec(&[self.workspace, self.id]).map_err(|_| Error::Identity)?;
        let url = Url::parse(self.public_url).map_err(|_| Error::Identity)?;
        if self.workspace.is_empty()
            || self.id.is_empty()
            || self.owner.is_empty()
            || self.account.is_empty()
            || self.account != profile.account
            || self.site != &hash(&namespace)[..32]
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port().is_some()
            || url.path() != self.base_path
            || !self.base_path.ends_with('/')
            || profile.url_template.matches("{site}").count() != 1
            || Url::parse(&profile.url_template.replace("{site}", self.site))
                .map_err(|_| Error::Identity)?
                != url
        {
            return Err(Error::Identity);
        }
        Ok(url.domain().ok_or(Error::Identity)?.into())
    }
    async fn mapping(&self, s: &impl Store, host: &str) -> Result<Option<Value>> {
        let v = s.get(&format!("host:{host}")).await?;
        if v.as_ref()
            .is_some_and(|m| m["site"] != self.site || m["owner"] != self.owner)
        {
            return Err(Error::Identity);
        }
        Ok(v)
    }
    async fn validate(&self, s: &impl Store, p: &Profile<'_>, embedding: bool) -> Result<String> {
        let host = self.hostname(p)?;
        if s.account() != self.account {
            return Err(Error::Identity);
        }
        s.inspect(&host, embedding).await?;
        self.mapping(s, &host).await?;
        Ok(host)
    }
}
impl Release<'_> {
    fn validate(&self) -> Result<String> {
        if !digest(self.digest) || !self.files.contains_key("index.html") || self.files.len() > 5000
        {
            return Err(Error::Artifact);
        }
        let mut size = 0u64;
        for (path, bytes) in self.files {
            size += bytes.len() as u64;
            if size > 512 * 1024 * 1024
                || bytes.len() > 128 * 1024 * 1024
                || path.contains(['\\', '#', '?', '%'])
                || path.chars().any(char::is_control)
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            {
                return Err(Error::Artifact);
            }
        }
        ancestors(self.files.get("embedding.json"))
    }
}
async fn grant(s: &impl Store, j: &impl Journal, keys: Vec<(String, String)>) -> Result<()> {
    for batch in keys.chunks(50) {
        let version = s.version().await?;
        j.guard().await?;
        s.update(&version, batch).await?;
    }
    Ok(())
}
/// Stage private bytes and the file allowlist. The caller must verify the
/// supplied files against its retained archive before calling this function.
pub async fn prepare(
    s: &impl Store,
    j: &impl Journal,
    p: &Profile<'_>,
    t: &Target<'_>,
    r: &Release<'_>,
) -> Result<()> {
    r.validate()?;
    t.validate(s, p, r.files.contains_key("embedding.json"))
        .await?;
    let mut keys = vec![];
    for (name, bytes) in r.files {
        let retained = shared(name);
        let key = if retained {
            format!("sites/{}/{name}", t.site)
        } else {
            keys.push((
                format!("file:{}:{}:{}", t.site, r.digest, hash(name.as_bytes())),
                "1".to_owned(),
            ));
            format!("sites/{}/releases/{}/{name}", t.site, r.digest)
        };
        let expected = (STANDARD.encode(Sha256::digest(bytes)), bytes.len() as u64);
        if retained
            && t.active_generation > 0
            && let Some(existing) = s.head(&key).await?
        {
            if existing != expected {
                return Err(Error::Drift);
            }
            continue;
        }
        j.guard().await?;
        s.create(&key, bytes, mime(name), &expected.0).await?;
        if s.head(&key).await?.as_ref() != Some(&expected) {
            return Err(Error::Drift);
        }
    }
    grant(s, j, keys).await
}

async fn serving_allowed(s: &impl Store, t: &Target<'_>) -> Result<()> {
    match s.get(&format!("deny:{}", t.site)).await? {
        None => Ok(()),
        Some(v) if v == 0 => Ok(()),
        _ => Err(Error::Suspended),
    }
}
/// Activate a prepared release, or explicitly disable the managed site with
/// None. After an ambiguous result only use reconcile for this generation.
pub async fn activate(
    s: &impl Store,
    j: &impl Journal,
    p: &Profile<'_>,
    t: &Target<'_>,
    generation: u64,
    r: Option<&Release<'_>>,
) -> Result<String> {
    if generation <= t.active_generation || generation > 9_007_199_254_740_991 {
        return Err(Error::Drift);
    }
    let (release, state, frames) = match r {
        Some(r) => (r.digest.to_string(), "active", r.validate()?),
        None => (
            format!("disabled-{generation}"),
            "disabled",
            "'none'".into(),
        ),
    };
    let host = t
        .validate(
            s,
            p,
            r.is_some_and(|r| r.files.contains_key("embedding.json")),
        )
        .await?;
    let mut version = s.version().await?;
    if r.is_some() {
        serving_allowed(s, t).await?
    }
    let previous = t.mapping(s, &host).await?;
    if let Some(old) = &previous {
        let n = old["generation"].as_u64().ok_or(Error::Drift)?;
        if n >= generation || t.active_release.is_some_and(|id| old["release"] != id) {
            return Err(Error::Drift);
        }
    }
    j.arm(generation, &release).await?;
    if let Some(r) = r {
        let assets = r
            .files
            .keys()
            .filter(|name| shared(name))
            .map(|name| {
                (
                    format!("asset:{}:{}", t.site, hash(name.as_bytes())),
                    "1".into(),
                )
            })
            .collect();
        grant(s, j, assets).await?;
        version = s.version().await?;
        serving_allowed(s, t).await?;
        if t.mapping(s, &host).await? != previous {
            return Err(Error::Drift);
        }
    }
    let value = json!({"site":t.site,"owner":t.owner,"generation":generation,"release":release,"basePath":t.base_path,"state":state,"frameAncestors":frames});
    j.guard().await?;
    s.update(&version, &[(format!("host:{host}"), value.to_string())])
        .await?;
    Ok(release)
}

/// Verify exact association before any separate public readback. No writes.
pub async fn reconcile(
    s: &impl Store,
    p: &Profile<'_>,
    t: &Target<'_>,
    generation: u64,
    r: Option<&Release<'_>>,
) -> Result<bool> {
    let host = t.hostname(p)?;
    if s.account() != t.account {
        return Err(Error::Identity);
    }
    let Some(mapping) = t.mapping(s, &host).await? else {
        return Ok(false);
    };
    if generation == 0 || mapping["generation"] != generation || mapping["basePath"] != t.base_path
    {
        return Ok(false);
    }
    Ok(match r {
        Some(r) => {
            serving_allowed(s, t).await?;
            mapping["state"] == "active"
                && mapping["release"] == r.digest
                && mapping["frameAncestors"] == r.validate()?
        }
        None => {
            mapping["state"] == "disabled"
                && mapping["release"] == format!("disabled-{generation}")
                && mapping["frameAncestors"] == "'none'"
        }
    })
}
/// The journal must authorize an explicit suspension or resume, independently
/// of a deployment. The policy gate is separate from the active generation.
pub async fn set_suspended(
    s: &impl Store,
    j: &impl Journal,
    p: &Profile<'_>,
    t: &Target<'_>,
    suspended: bool,
) -> Result<()> {
    let host = t.validate(s, p, false).await?;
    let version = s.version().await?;
    t.mapping(s, &host).await?;
    j.guard().await?;
    s.update(
        &version,
        &[(format!("deny:{}", t.site), u8::from(suspended).to_string())],
    )
    .await
}

#[cfg(feature = "sdk")]
pub mod sdk;
