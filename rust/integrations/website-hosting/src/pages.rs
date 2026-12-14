//! Direct Upload for Cloudflare Pages. After arming, recover only via reconcile.
use crate::{Error, probe};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{
    Client,
    multipart::{Form, Part},
    redirect,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub struct Target<'a> {
    pub account: &'a str,
    pub project: &'a str,
    pub remote_id: &'a str,
    pub branch: &'a str,
    pub public_url: &'a str,
    pub active_release: Option<&'a str>,
}
pub struct Attempt<'a> {
    pub id: &'a str,
    pub marker: &'a str,
}
impl Attempt<'_> {
    fn metadata(&self) -> Result<(&str, String), Error> {
        if self.id.is_empty()
            || self.marker.len() != 64
            || !self.marker.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::InvalidArtifact);
        }
        use std::fmt::Write;
        let mut tag = String::from("Ubeeq attempt ");
        for byte in Sha256::digest(self.id.as_bytes()) {
            write!(tag, "{byte:02x}").unwrap();
        }
        Ok((&self.marker[..40], tag))
    }
}
pub trait Journal: Sync {
    /// Check current scope, lease and permission before each asset mutation.
    fn before_upload(&self) -> impl Future<Output = Result<(), Error>> + Send;
    /// Durably reserve the sole deployment POST for this attempt and artifact.
    fn arm(
        &self,
        attempt: &Attempt<'_>,
        manifest: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn save(&self, release_id: &str) -> impl Future<Output = Result<(), Error>> + Send;
}
pub enum Request<'a> {
    Read(&'a str),
    Assets {
        operation: &'static str,
        jwt: &'a str,
        body: Value,
    },
    Deploy {
        path: &'a str,
        fields: Value,
        files: &'a BTreeMap<String, Vec<u8>>,
    },
}
pub trait Provider: Sync {
    fn request(&self, request: Request<'_>) -> impl Future<Output = Result<Value, Error>> + Send;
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
    async fn request(&self, request: Request<'_>) -> Result<Value, Error> {
        let root = "https://api.cloudflare.com/client/v4";
        let account_url = |path: &str| format!("{root}/accounts/{path}");
        let req = match request {
            Request::Read(path) => self.client.get(account_url(path)).bearer_auth(&self.token),
            Request::Assets {
                operation,
                jwt,
                body,
            } => self
                .client
                .post(format!("{root}/pages/assets/{operation}"))
                .bearer_auth(jwt)
                .header("content-type", "application/json")
                .body(body.to_string()),
            Request::Deploy {
                path,
                fields,
                files,
            } => {
                let mut form = Form::new();
                for (name, value) in fields.as_object().ok_or(Error::InvalidArtifact)? {
                    form = form.text(
                        name.clone(),
                        value.as_str().ok_or(Error::InvalidArtifact)?.to_owned(),
                    );
                }
                for name in ["_redirects", "_headers"] {
                    if let Some(bytes) = files.get(name) {
                        form = form.part(
                            name,
                            Part::bytes(bytes.clone())
                                .file_name(name)
                                .mime_str("application/octet-stream")
                                .map_err(|_| Error::InvalidArtifact)?,
                        );
                    }
                }
                self.client
                    .post(account_url(path))
                    .bearer_auth(&self.token)
                    .multipart(form)
            }
        };
        let body = crate::response_json(req).await?;
        if body["success"] != true {
            return Err(Error::Rejected);
        }
        Ok(body["result"].clone())
    }
}
fn identifier(id: &str) -> Result<&str, Error> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(Error::InvalidTarget);
    }
    Ok(id)
}
async fn project(api: &impl Provider, t: &Target<'_>) -> Result<(String, Value), Error> {
    let url = probe::base(t.public_url)?;
    if url.path() != "/"
        || t.account.len() != 32
        || !t.account.bytes().all(|b| b.is_ascii_hexdigit())
        || t.project.is_empty()
        || t.project.starts_with('-')
        || !t
            .project
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || t.branch.is_empty()
        || t.remote_id.is_empty()
    {
        return Err(Error::InvalidTarget);
    }
    let path = format!("{}/pages/projects/{}", t.account, t.project);
    let p = api.request(Request::Read(&path)).await?;
    let host = url.host_str().ok_or(Error::InvalidTarget)?;
    if p["id"] != t.remote_id
        || p["production_branch"] != t.branch
        || !(p["subdomain"] == host
            || p["domains"]
                .as_array()
                .is_some_and(|ds| ds.iter().any(|d| d == host)))
    {
        return Err(Error::InvalidTarget);
    }
    if !p["source"].is_null() {
        return Err(Error::GitConflict);
    }
    Ok((path, p))
}
pub fn asset_hash(path: &str, bytes: &[u8]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(STANDARD.encode(bytes).as_bytes());
    if let Some(ext) = std::path::Path::new(path).extension() {
        h.update(ext.as_encoded_bytes());
    }
    h.finalize().to_hex()[..32].to_string()
}
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Unknown,
    Pending(String),
    Activated(String),
}
pub async fn publish(
    api: &impl Provider,
    journal: &impl Journal,
    t: &Target<'_>,
    a: &Attempt<'_>,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<Outcome, Error> {
    let (hash, message) = a.metadata()?;
    crate::validate_artifact(files, a.marker, 25 * 1024 * 1024)?;
    let (path, _) = project(api, t).await?;
    let session = api
        .request(Request::Read(&format!("{path}/upload-token")))
        .await?;
    let jwt = session["jwt"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::InvalidResponse)?;
    let mut manifest = BTreeMap::new();
    let mut assets = BTreeMap::new();
    for (p, b) in files {
        if matches!(p.as_str(), "_redirects" | "_headers") {
            continue;
        }
        let key = asset_hash(p, b);
        manifest.insert(format!("/{p}"), key.clone());
        assets.insert(key, (p, b));
    }
    let hashes = json!({"hashes":manifest.values().collect::<Vec<_>>()});
    let missing = api
        .request(Request::Assets {
            operation: "check-missing",
            jwt,
            body: hashes.clone(),
        })
        .await?;
    let missing = missing.as_array().ok_or(Error::InvalidResponse)?;
    if missing.len() > files.len()
        || missing
            .iter()
            .any(|v| !v.as_str().is_some_and(|s| assets.contains_key(s)))
    {
        return Err(Error::InvalidResponse);
    }
    let mut seen = BTreeSet::new();
    for key in missing.iter().filter_map(Value::as_str) {
        if !seen.insert(key) {
            continue;
        }
        let (p, b) = assets[key];
        journal.before_upload().await?;
        api.request(Request::Assets{operation:"upload",jwt,body:json!([{"key":key,"value":STANDARD.encode(b),"base64":true,"metadata":{"contentType":probe::mime(p)}}])}).await?;
    }
    journal.before_upload().await?;
    api.request(Request::Assets {
        operation: "upsert-hashes",
        jwt,
        body: hashes,
    })
    .await?;
    let (_, p) = project(api, t).await?;
    if t.active_release
        .is_some_and(|id| p["canonical_deployment"]["id"] != id)
    {
        return Err(Error::Drift);
    }
    let manifest = json!(manifest).to_string();
    journal.arm(a, &manifest).await?;
    let deployment=api.request(Request::Deploy{path:&format!("{path}/deployments"),fields:json!({"manifest":manifest,"branch":t.branch,"commit_hash":hash,"commit_message":message,"commit_dirty":"false"}),files}).await?;
    let id = identifier(deployment["id"].as_str().ok_or(Error::InvalidResponse)?)
        .map_err(|_| Error::InvalidResponse)?;
    journal.save(id).await?;
    reconcile(api, t, a, Some(id)).await
}
pub async fn reconcile(
    api: &impl Provider,
    t: &Target<'_>,
    a: &Attempt<'_>,
    saved: Option<&str>,
) -> Result<Outcome, Error> {
    let (hash, message) = a.metadata()?;
    let (path, p) = project(api, t).await?;
    let matches = |d: &Value| {
        let m = &d["deployment_trigger"]["metadata"];
        d["environment"] == "production"
            && m["commit_hash"] == hash
            && m["commit_message"] == message
    };
    let rows;
    let id = if let Some(id) = saved {
        identifier(id)?
    } else {
        rows = api
            .request(Request::Read(&format!(
                "{path}/deployments?env=production&per_page=100"
            )))
            .await?;
        let mut candidates = rows
            .as_array()
            .ok_or(Error::InvalidResponse)?
            .iter()
            .filter(|d| matches(d));
        let Some(d) = candidates.next() else {
            return Ok(Outcome::Unknown);
        };
        if candidates.next().is_some() {
            return Ok(Outcome::Unknown);
        }
        identifier(d["id"].as_str().ok_or(Error::InvalidResponse)?)?
    };
    let d = api
        .request(Request::Read(&format!("{path}/deployments/{id}")))
        .await?;
    if d["id"] != id || !matches(&d) {
        return Err(Error::InvalidTarget);
    }
    Ok(
        if d["latest_stage"]["status"] == "success" && p["canonical_deployment"]["id"] == id {
            Outcome::Activated(id.into())
        } else {
            Outcome::Pending(id.into())
        },
    )
}
