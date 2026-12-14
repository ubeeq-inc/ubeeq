//! Short-lived private asset links. A signed claim is never a substitute for
//! the current entitlement or the host's storage and publication policy.
use super::{recovery::Actor, *};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::hmac;
use time::Duration;
pub mod cache;

#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    Invalid,
    Access,
    Preparing,
    Unavailable,
    MissingPurchase,
    Gallery,
}
impl Denied {
    pub fn http(&self) -> (u16, &'static str) {
        match self {
            Self::Invalid => (403, "invalid_download"),
            Self::Access => (403, "access_denied"),
            Self::Preparing => (409, "preparing_download"),
            Self::Unavailable => (409, "content_unavailable"),
            Self::MissingPurchase => (404, "purchase_not_found"),
            Self::Gallery => (403, "gallery_access_required"),
        }
    }
}
pub type Decision<T> = std::result::Result<T, Denied>;

/// Internal rows for a trusted host. Verify every source before serving a
/// cached package. Never include these records in the public HTTP response.
#[derive(PartialEq)]
pub struct PrivateAsset {
    pub asset: V,
    pub sources: Vec<V>,
}
impl PrivateAsset {
    pub fn verify_bytes(&self, bytes: &[u8]) -> Decision<()> {
        if self.asset["byteLength"] != bytes.len() || self.asset["checksum"] != digest(bytes) {
            return Err(Denied::Unavailable);
        }
        Ok(())
    }
}
pub struct Links {
    key: hmac::Key,
    base: String,
}
fn safe_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:-.".contains(&b))
}
fn authorized(
    tx: &impl Transaction,
    customer: &str,
    id: &str,
    at: OffsetDateTime,
) -> Result<Option<V>> {
    let Some(asset) = tx.get("asset", id)? else {
        return Ok(None);
    };
    if asset["deploymentId"] != tx.deployment() || asset["id"] != id || !safe_id(id) {
        return Err(Error::ForeignScope);
    }
    let now = stamp(at)?;
    for grant in tx.list("entitlement")? {
        if grant["customerId"] == customer
            && same(&asset, &grant)
            && active(&grant, &now)?
            && array(&grant["assetIds"])?.iter().any(|v| v == id)
        {
            return Ok(Some(asset));
        }
    }
    Ok(None)
}

impl Links {
    pub fn new(base: &str, secret: &str) -> Result<Self> {
        let url = url::Url::parse(base).map_err(|_| Error::InvalidRecord)?;
        if secret.encode_utf16().count() < 32
            || !(url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))))
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()),
            base: url
                .as_str()
                .strip_suffix('/')
                .unwrap_or(url.as_str())
                .to_owned(),
        })
    }
    fn issue(&self, asset: &V, customer: &str, at: OffsetDateTime) -> Result<V> {
        let id = string(&asset["id"])?;
        if !safe_id(id) {
            return Err(Error::InvalidAsset);
        }
        let expiry = stamp(
            at.checked_add(Duration::minutes(5))
                .ok_or(Error::InvalidRecord)?,
        )?;
        let payload=B64.encode(json!({"assetId":id,"customerId":customer,"expiresAt":expiry,"deploymentId":asset["deploymentId"]}).to_string());
        if payload.len() > 4000 {
            return Err(Error::InvalidRecord);
        }
        let sig = B64.encode(hmac::sign(
            &self.key,
            format!("download:{payload}").as_bytes(),
        ));
        Ok(
            json!({"url":format!("{}/api/private-assets/{id}?token={payload}.{sig}",self.base),"expiresAt":expiry}),
        )
    }
    pub fn authorize(
        &self,
        tx: &impl Transaction,
        config: &Config<'_>,
        actor: &Actor<'_>,
        id: &str,
        at: OffsetDateTime,
    ) -> Result<Decision<V>> {
        let member = actor.customer(tx, config, at, None)?;
        let customer = string(&member["id"])?;
        let Some(asset) = authorized(tx, customer, id, at)? else {
            return Ok(Err(Denied::Access));
        };
        Ok(match asset["state"].as_str() {
            Some("available") => Ok(self.issue(&asset, customer, at)?),
            Some("preparing") => Err(Denied::Preparing),
            _ => Err(Denied::Unavailable),
        })
    }
    fn claims(&self, tenant: &str, id: &str, token: &str, at: OffsetDateTime) -> Option<String> {
        let (payload, signature) = token.split_once('.')?;
        if payload.is_empty() || payload.len() > 4000 || signature.len() != 43 {
            return None;
        }
        hmac::verify(
            &self.key,
            format!("download:{payload}").as_bytes(),
            &B64.decode(signature).ok()?,
        )
        .ok()?;
        let claims: V = serde_json::from_slice(&B64.decode(payload).ok()?).ok()?;
        if claims["assetId"] != id
            || claims["deploymentId"] != tenant
            || OffsetDateTime::parse(claims["expiresAt"].as_str()?, &Rfc3339).ok()? <= at
        {
            return None;
        }
        Some(string(&claims["customerId"]).ok()?.to_owned())
    }
    /// Resolve before external I/O and again before delivery. Reject changed
    /// rows, unavailable originals, and any current host policy denial.
    pub fn resolve(
        &self,
        tx: &impl Transaction,
        id: &str,
        token: &str,
        at: OffsetDateTime,
    ) -> Result<Decision<PrivateAsset>> {
        let Some(customer) = self.claims(tx.deployment(), id, token, at) else {
            return Ok(Err(Denied::Invalid));
        };
        let Some(member) = tx.get("customer", &customer)? else {
            return Ok(Err(Denied::Access));
        };
        if member["deploymentId"] != tx.deployment()
            || member["id"] != customer
            || member["ownerId"] != customer
            || member["environment"] != "live"
            || !member["erasedAt"].is_null()
        {
            return Ok(Err(Denied::Access));
        }
        let Some(asset) = authorized(tx, &customer, id, at)? else {
            return Ok(Err(Denied::Access));
        };
        if asset["state"] != "available" {
            return Ok(Err(Denied::Unavailable));
        }
        let mut sources = vec![];
        for pack in tx.list("package")?.iter().filter(|p| p["assetId"] == id) {
            if !same(pack, &asset) {
                return Ok(Err(Denied::Unavailable));
            }
            let Some(offer) = tx.get("offer", string(&pack["offerVersionId"])?)? else {
                return Ok(Err(Denied::Unavailable));
            };
            if !same(&asset, &offer) {
                return Ok(Err(Denied::Unavailable));
            }
            for key in array(&offer["files"])? {
                let Some(source) = tx.get("asset", string(key)?)? else {
                    return Ok(Err(Denied::Unavailable));
                };
                if !same(&asset, &source) || source["state"] != "available" || source["id"] != *key
                {
                    return Ok(Err(Denied::Unavailable));
                }
                sources.push(source);
            }
        }
        Ok(Ok(PrivateAsset { asset, sources }))
    }
}
mod gallery;
pub use gallery::{Gallery, Selection};
/// ASCII Content-Disposition filename with a MIME-compatible extension.
pub fn filename(label: &str, mime: &str) -> String {
    let ext = match mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/jpeg" => "jpg jpeg jpe",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/avif" => "avif",
        "image/tiff" => "tif tiff",
        "image/svg+xml" => "svg",
        "image/bmp" => "bmp",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/pdf" => "pdf",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/wav" => "wav",
        "audio/ogg" => "ogg",
        _ => "",
    };
    let raw: String = label
        .encode_utf16()
        .map(|v| {
            u8::try_from(v)
                .ok()
                .filter(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
                .unwrap_or(b'_') as char
        })
        .collect();
    let name = match raw.trim_matches('.') {
        "" => "download",
        s => s,
    };
    if ext.is_empty() {
        return name[..name.len().min(150)].to_owned();
    }
    let (stem, suffix) = name
        .rsplit_once('.')
        .filter(|(_, tail)| ext.split(' ').any(|s| s.eq_ignore_ascii_case(tail)))
        .unwrap_or((name, ext.split(' ').next().unwrap()));
    format!("{}.{suffix}", &stem[..stem.len().min(149 - suffix.len())])
}
