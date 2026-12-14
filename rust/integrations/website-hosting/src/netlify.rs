//! Draft uploads and explicit promotion. Only the provider client sees OAuth.
//! A failed or ambiguous promotion must be followed by read-only reconciliation.
use crate::{Draft, Error, Journal};
use reqwest::{Client, Method, Url, redirect};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub struct Target<'a> {
    pub site: &'a str,
    pub account: &'a str,
    pub public_url: &'a str,
    pub git_handoff: bool,
}

pub trait Provider: Sync {
    fn request(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Value, Error>> + Send;
    fn delay(&self) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(Duration::from_secs(1))
    }
}

pub struct Api {
    client: Client,
    token: String,
}
impl Api {
    pub fn new(token: String) -> Result<Self, Error> {
        if token.trim().is_empty() {
            return Err(Error::MissingAuthorization);
        }
        let client = Client::builder()
            .https_only(true)
            .redirect(redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Rejected)?;
        Ok(Self { client, token })
    }
}
impl Provider for Api {
    async fn request(&self, method: Method, path: &str, body: Vec<u8>) -> Result<Value, Error> {
        if !path.starts_with("/api/v1/") {
            return Err(Error::InvalidTarget);
        }
        let mut req = self
            .client
            .request(method.clone(), format!("https://api.netlify.com{path}"))
            .bearer_auth(&self.token);
        if !body.is_empty() || method == Method::PUT {
            let mime = if method == Method::PUT {
                "application/octet-stream"
            } else {
                "application/json"
            };
            req = req.header("content-type", mime).body(body);
        }
        let mut response = req.send().await.map_err(|_| Error::Unknown)?;
        match response.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err(Error::MissingAuthorization),
            429 => {
                return Err(Error::RateLimited(
                    response
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok()?.parse().ok()),
                ));
            }
            500.. => return Err(Error::Unknown),
            _ => return Err(Error::Rejected),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unknown)? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(Error::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
    }
}

fn identifier(value: &str) -> Result<&str, Error> {
    if value.is_empty()
        || value.len() > 255
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err(Error::InvalidTarget);
    }
    Ok(value)
}
fn published(site: &Value) -> Result<&str, Error> {
    if site["published_deploy"].is_null() {
        return Ok("");
    }
    identifier(
        site["published_deploy"]["id"]
            .as_str()
            .ok_or(Error::InvalidResponse)?,
    )
}

async fn site(api: &impl Provider, t: &Target<'_>) -> Result<Value, Error> {
    let url = crate::probe::base(t.public_url)?;
    if url.path() != "/" || t.account.is_empty() {
        return Err(Error::InvalidTarget);
    }
    let path = format!("/api/v1/sites/{}", identifier(t.site)?);
    let site = api.request(Method::GET, &path, vec![]).await?;
    if site["id"] != t.site || site["account_id"] != t.account {
        return Err(Error::InvalidTarget);
    }
    if !t.git_handoff
        && ["build_settings", "repo"]
            .iter()
            .any(|k| site[*k]["repo_url"].as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(Error::GitConflict);
    }
    let custom = site["custom_domain"]
        .as_str()
        .map(|s| format!("https://{s}/"));
    if ![
        site["ssl_url"].as_str(),
        site["url"].as_str(),
        custom.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| Url::parse(s).is_ok_and(|u| u.origin() == url.origin()))
    {
        return Err(Error::InvalidTarget);
    }
    Ok(site)
}

async fn deploy(api: &impl Provider, t: &Target<'_>, d: &Draft) -> Result<Value, Error> {
    let path = format!("/api/v1/deploys/{}", identifier(&d.release_id)?);
    let row = api.request(Method::GET, &path, vec![]).await?;
    check_deploy(&row, t, d)?;
    Ok(row)
}
fn check_deploy(row: &Value, t: &Target<'_>, d: &Draft) -> Result<(), Error> {
    if row["id"] != d.release_id || row["site_id"] != t.site {
        return Err(Error::InvalidTarget);
    }
    Ok(())
}

pub async fn prepare(
    api: &impl Provider,
    journal: &impl Journal,
    t: &Target<'_>,
    marker: &str,
    files: &BTreeMap<String, Vec<u8>>,
    saved: Option<Draft>,
) -> Result<Draft, Error> {
    if !files.contains_key("index.html")
        || !files
            .get("ubeeq-release.json")
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
            .is_some_and(|v| v["release"] == marker)
        || files.len() > 20000
        || marker.len() != 64
        || !marker.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::InvalidArtifact);
    }
    let mut index = BTreeMap::new();
    let mut by_hash = BTreeMap::new();
    let mut size = 0usize;
    for (name, bytes) in files {
        size += bytes.len();
        if bytes.len() > 25 * 1024 * 1024
            || size > 512 * 1024 * 1024
            || !crate::probe::safe_path(name)
        {
            return Err(Error::InvalidArtifact);
        }
        // SHA-1 is the provider's missing-file protocol, not release integrity.
        let hash: String = Sha1::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        index.insert(format!("/{name}"), hash.clone());
        by_hash.insert(hash, (name, bytes));
    }
    let current = site(api, t).await?;
    let (draft, mut row) = if let Some(d) = saved {
        let row = deploy(api, t, &d).await?;
        (d, row)
    } else {
        let previous_release_id = published(&current)?.to_owned();
        let path = format!("/api/v1/sites/{}/deploys?title={marker}", t.site);
        let body = json!({"draft":true,"async":true,"files":index})
            .to_string()
            .into_bytes();
        journal.begin_draft(marker, &previous_release_id).await?;
        let row = api.request(Method::POST, &path, body).await?;
        let release_id = identifier(row["id"].as_str().ok_or(Error::InvalidResponse)?)?.to_owned();
        let d = Draft {
            release_id,
            previous_release_id,
        };
        check_deploy(&row, t, &d)?;
        journal.save(&d).await?;
        (d, row)
    };
    for _ in 0..8 {
        if row["state"] != "preparing" {
            break;
        }
        api.delay().await;
        row = deploy(api, t, &draft).await?;
    }
    if row["state"] == "preparing" {
        return Err(Error::Processing);
    }
    if row["state"] == "error" {
        return Err(Error::Rejected);
    }
    let mut missing = BTreeSet::new();
    if !row["required"].is_null() {
        let required = row["required"]
            .as_array()
            .filter(|v| v.len() <= files.len())
            .ok_or(Error::InvalidResponse)?;
        for digest in required {
            let digest = digest
                .as_str()
                .filter(|s| by_hash.contains_key(*s))
                .ok_or(Error::InvalidResponse)?;
            missing.insert(digest);
        }
    }
    for hash in missing {
        let (path, bytes) = by_hash[hash];
        let mut url = Url::parse("https://api.netlify.com").map_err(|_| Error::InvalidTarget)?;
        url.path_segments_mut()
            .map_err(|_| Error::InvalidTarget)?
            .extend(["api", "v1", "deploys", &draft.release_id, "files"])
            .extend(path.split('/'));
        journal.before_upload().await?;
        api.request(Method::PUT, url.path(), bytes.clone()).await?;
    }
    Ok(draft)
}

/// True only if the selected site and account still serve this exact draft.
pub async fn reconcile(api: &impl Provider, t: &Target<'_>, d: &Draft) -> Result<bool, Error> {
    identifier(&d.release_id)?;
    Ok(published(&site(api, t).await?)? == d.release_id)
}

pub async fn activate(
    api: &impl Provider,
    journal: &impl Journal,
    t: &Target<'_>,
    d: &Draft,
) -> Result<bool, Error> {
    identifier(t.site)?;
    let mut row = deploy(api, t, d).await?;
    for _ in 0..8 {
        if row["state"] == "ready" || row["state"] == "error" {
            break;
        }
        api.delay().await;
        row = deploy(api, t, d).await?;
    }
    if row["state"] != "ready" {
        return Err(Error::Processing);
    }
    let current = site(api, t).await?;
    if published(&current)? != d.previous_release_id {
        return Err(Error::Drift);
    }
    let path = format!("/api/v1/sites/{}/deploys/{}/restore", t.site, d.release_id);
    journal.arm(d).await?;
    api.request(Method::POST, &path, vec![]).await?;
    reconcile(api, t, d).await
}
