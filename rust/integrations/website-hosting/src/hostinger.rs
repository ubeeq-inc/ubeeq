//! Hostinger static root replacement for an already approved destination.
//! Uploads are resumable. Deployment is a single fenced, non-repeatable POST.
use crate::{Error, probe};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
mod http;
pub use http::Http;

pub struct Target<'a> {
    pub account: &'a str,
    pub username: &'a str,
    pub domain: &'a str,
    pub public_url: &'a str,
    pub base_path: &'a str,
    pub adoption: &'a str,
    pub active_release: Option<&'a str>,
}

pub struct Release<'a> {
    pub attempt_id: &'a str,
    pub marker: &'a str,
    /// The caller must verify the retained archive and its files against the pinned artifact.
    pub archive: &'a [u8],
    pub files: &'a BTreeMap<String, Vec<u8>>,
}

pub struct Policy<'a> {
    pub upload_hosts: &'a [String],
    pub max_archive_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub archive: String,
    pub started_ms: u64,
    pub offset: usize,
    pub uploaded: bool,
    pub deploy_requested: bool,
}

/// Scope all calls to one attempt, destination, immutable digest and credential.
/// Check the lease, current authorization and expected checkpoint on every write.
pub trait Journal: Sync {
    fn now_ms(&self) -> u64;
    fn guard(&self) -> impl Future<Output = Result<(), Error>> + Send;
    fn save(&self, next: &Checkpoint) -> impl Future<Output = Result<(), Error>> + Send;
    /// Atomically reserve the only deploy request. A second reservation must fail.
    fn arm(&self, next: &Checkpoint) -> impl Future<Output = Result<(), Error>> + Send;
}

pub enum Tus<'a> {
    Head,
    Create(usize),
    Patch(usize, &'a [u8]),
}
pub struct Reply {
    pub status: u16,
    pub length: Option<usize>,
    pub offset: Option<usize>,
}
/// Session credentials are transient. Never include them in diagnostics or checkpoints.
pub struct Session {
    pub url: Url,
    pub auth: String,
    pub rest_auth: String,
}
pub trait Transport: Sync {
    fn api(
        &self,
        path: &str,
        body: Option<Value>,
    ) -> impl Future<Output = Result<Value, Error>> + Send;
    fn upload(
        &self,
        session: &Session,
        request: Tus<'_>,
    ) -> impl Future<Output = Result<Reply, Error>> + Send;
}

impl Target<'_> {
    fn validate(&self) -> Result<(), Error> {
        let url = probe::base(self.public_url)?;
        if url.domain() != Some(self.domain)
            || url.port().is_some()
            || url.path() != "/"
            || self.base_path != "/"
            || !matches!(self.adoption, "replace_root" | "replace_existing_root")
            || self.account.is_empty()
            || self.username.is_empty()
            || self.username.len() > 500
            || matches!(self.username, "." | "..")
            || !self
                .username
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.@".contains(&c))
            || self.domain.split('.').any(|part| {
                part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(Error::InvalidTarget);
        }
        Ok(())
    }
    fn path(&self, suffix: &str) -> String {
        format!(
            "/api/hosting/v1/accounts/{}/websites/{}{}",
            self.username.replace('@', "%40"),
            self.domain,
            suffix
        )
    }
    async fn discover(&self, http: &impl Transport) -> Result<(), Error> {
        let mut found = false;
        for page in 1..=100 {
            let v = http
                .api(
                    &format!("/api/hosting/v1/websites?per_page=100&page={page}"),
                    None,
                )
                .await?;
            let rows = v["data"].as_array().ok_or(Error::InvalidResponse)?;
            for row in rows {
                if row["domain"] == self.domain
                    && (row["client_id"] == self.account
                        || row["client_id"]
                            .as_u64()
                            .is_some_and(|n| n.to_string() == self.account))
                {
                    if found
                        || row["username"] != self.username
                        || row["website_type"] != "other"
                        || row["is_enabled"] != true
                        || !matches!(row["vhost_type"].as_str(), Some("main" | "addon"))
                    {
                        return Err(Error::InvalidTarget);
                    }
                    found = true;
                }
            }
            let done = match v["meta"].get("last_page") {
                None => rows.len() < 100,
                Some(last) => page >= last.as_u64().ok_or(Error::InvalidResponse)?,
            };
            if done {
                return found.then_some(()).ok_or(Error::InvalidTarget);
            }
        }
        Err(Error::InvalidResponse)
    }
    async fn adoption(&self, http: &impl Transport, archive: Option<&str>) -> Result<(), Error> {
        self.discover(http).await?;
        let setup = http
            .api(
                &format!("/api/hosting/v1/onboardings?domain={}", self.domain),
                None,
            )
            .await?;
        if list(&setup)?
            .iter()
            .any(|r| r["domain"] == self.domain && r["status"] != "completed")
        {
            return Err(Error::Processing);
        }
        let git = http
            .api(&self.path("/git/auto-deployments/settings"), None)
            .await?;
        if !git.is_object()
            || git["is_enabled"] == true
            || ["repository", "repository_url", "installation_uuid"]
                .iter()
                .any(|k| !git[*k].is_null() && git[*k] != "")
        {
            return Err(Error::GitConflict);
        }
        if !list(&http.api(&self.path("/git/repositories"), None).await?)?.is_empty() {
            return Err(Error::GitConflict);
        }
        let root = format!(
            "/api/hosting/v1/accounts/{}/domains/{}/files",
            self.username.replace('@', "%40"),
            self.domain
        );
        let v = http
            .api(&format!("{root}?max_depth=1&max_items=1"), None)
            .await?;
        let items = v["items"].as_array().ok_or(Error::InvalidResponse)?;
        let count = v["total_items"].as_u64().ok_or(Error::InvalidResponse)?;
        if items.len() != count.min(1) as usize {
            return Err(Error::InvalidResponse);
        }
        if count == 0
            || (count == 1
                && archive
                    .is_some_and(|name| items[0]["name"] == name && items[0]["type"] == "file"))
        {
            return Ok(());
        }
        if let Some(active) = self.active_release {
            let v = http
                .api(
                    &format!("{root}/content?path=ubeeq-release.json&max_lines=10"),
                    None,
                )
                .await?;
            let release: Value = serde_json::from_str(v["content"].as_str().ok_or(Error::Drift)?)
                .map_err(|_| Error::Drift)?;
            if release["release"] != active {
                return Err(Error::Drift);
            }
        } else if self.adoption != "replace_existing_root" {
            return Err(Error::Drift);
        }
        Ok(())
    }
}
fn list(v: &Value) -> Result<&[Value], Error> {
    v.as_array()
        .or_else(|| v["data"].as_array())
        .map(Vec::as_slice)
        .ok_or(Error::InvalidResponse)
}
fn session(v: &Value, policy: &Policy<'_>, archive: &str) -> Result<Session, Error> {
    let field = |name: &str| {
        v[name]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(Error::InvalidResponse)
    };
    let mut url = Url::parse(field("url")?).map_err(|_| Error::InvalidTarget)?;
    let host = url.domain().ok_or(Error::InvalidTarget)?;
    let known = host
        .strip_prefix("srv")
        .and_then(|s| s.strip_suffix("-files.hstgr.io"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (!known && !policy.upload_hosts.iter().any(|s| s == host))
    {
        return Err(Error::InvalidTarget);
    }
    url.path_segments_mut()
        .map_err(|_| Error::InvalidTarget)?
        .pop_if_empty()
        .push(archive);
    url.set_query(Some("override=true"));
    Ok(Session {
        url,
        auth: field("auth_key")?.into(),
        rest_auth: field("rest_auth_key")?.into(),
    })
}

fn executable(path: &str) -> bool {
    let Some((_, suffix)) = path.rsplit_once('.') else {
        return false;
    };
    let lower = suffix.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "phtml" | "phar" | "cgi" | "py" | "sh" | "env" | "map"
    ) || lower
        .strip_prefix("php")
        .is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()))
}

async fn upload(
    http: &impl Transport,
    j: &impl Journal,
    t: &Target<'_>,
    r: &Release<'_>,
    policy: &Policy<'_>,
    cp: &mut Checkpoint,
    resume: bool,
) -> Result<(), Error> {
    let check_time = |start| match j.now_ms().checked_sub(start) {
        Some(0..=600000) => Ok(()),
        _ => Err(Error::Rejected),
    };
    check_time(cp.started_ms)?;
    j.guard().await?;
    let v = http
        .api(
            "/api/hosting/v1/files/upload-urls",
            Some(json!({"username":t.username,"domain":t.domain})),
        )
        .await?;
    let s = session(&v, policy, &cp.archive)?;
    let len = r.archive.len();
    let mut create = true;
    if resume {
        let reply = http.upload(&s, Tus::Head).await?;
        if reply.status != 404 {
            if !(200..300).contains(&reply.status) || reply.length != Some(len) {
                return Err(Error::Drift);
            }
            cp.offset = reply.offset.filter(|&n| n <= len).ok_or(Error::Drift)?;
            create = false;
        }
    }
    if create {
        cp.offset = 0;
        check_time(cp.started_ms)?;
        j.save(cp).await?;
        if http.upload(&s, Tus::Create(len)).await?.status != 201 {
            return Err(Error::Unknown);
        }
    }
    while cp.offset < len {
        check_time(cp.started_ms)?;
        j.guard().await?;
        let end = (cp.offset + 1024 * 1024).min(len);
        let result = http
            .upload(&s, Tus::Patch(cp.offset, &r.archive[cp.offset..end]))
            .await?;
        if result.status != 204 || result.offset != Some(end) {
            return Err(Error::Unknown);
        }
        cp.offset = end;
        j.save(cp).await?;
    }
    cp.uploaded = true;
    j.save(cp).await
}

/// On success, keep the prior serving pointer until reconcile confirms this release.
/// An armed checkpoint always takes the read-only path, including after a timeout.
pub async fn publish(
    http: &impl Transport,
    j: &impl Journal,
    t: &Target<'_>,
    r: &Release<'_>,
    policy: &Policy<'_>,
    saved: Option<&Checkpoint>,
) -> Result<(), Error> {
    t.validate()?;
    crate::validate_artifact(r.files, r.marker, 8 * 1024 * 1024)?;
    if r.attempt_id.is_empty()
        || r.archive.is_empty()
        || r.archive.len() > policy.max_archive_bytes
        || r.files.len() > 10000
        || r.files.keys().any(|p| executable(p))
    {
        return Err(Error::InvalidArtifact);
    }
    use std::fmt::Write;
    let mut archive = String::from("ubeeq-");
    for b in Sha256::digest(r.attempt_id.as_bytes()) {
        write!(archive, "{b:02x}").unwrap();
    }
    archive.push_str(".zip");
    if let Some(cp) = saved {
        if cp.archive != archive
            || cp.offset > r.archive.len()
            || (cp.uploaded && cp.offset != r.archive.len())
            || (cp.deploy_requested && !cp.uploaded)
        {
            return Err(Error::Drift);
        }
        if cp.deploy_requested {
            return Ok(());
        }
    }
    j.guard().await?;
    t.adoption(http, saved.map(|c| c.archive.as_str())).await?;
    let mut cp = saved.cloned().unwrap_or_else(|| Checkpoint {
        archive,
        started_ms: j.now_ms(),
        offset: 0,
        uploaded: false,
        deploy_requested: false,
    });
    if !cp.uploaded {
        upload(http, j, t, r, policy, &mut cp, saved.is_some()).await?;
    }
    t.adoption(http, Some(&cp.archive)).await?;
    t.discover(http).await?;
    cp.deploy_requested = true;
    j.arm(&cp).await?;
    http.api(&t.path("/deploy"), Some(json!({"archive_path":cp.archive})))
        .await?;
    Ok(())
}

pub async fn reconcile(
    reader: &impl probe::PublicReader,
    t: &Target<'_>,
    r: &Release<'_>,
) -> Result<probe::Evidence, Error> {
    t.validate()?;
    crate::validate_artifact(r.files, r.marker, 8 * 1024 * 1024)?;
    probe::verify_samples(reader, t.public_url, r.marker, r.files, true).await
}
