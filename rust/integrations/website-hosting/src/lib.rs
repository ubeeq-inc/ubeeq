//! Hosting protocols for already approved, immutable website artifacts.
//! The caller owns tenant scope, durable checkpoints, and access revocation.
pub mod hostinger;
pub mod netlify;
pub mod probe;
pub mod sftp;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidTarget,
    GitConflict,
    InvalidArtifact,
    InvalidResponse,
    MissingAuthorization,
    RateLimited(Option<u64>),
    Rejected,
    Unknown,
    Processing,
    Drift,
    Fenced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub release_id: String,
    pub previous_release_id: String,
}

/// Implementations must use a durable conditional write. A failed guard
/// prevents the corresponding side effect, even on resumed attempts.
pub trait Journal: Sync {
    /// Reserve creation for this attempt before the request. If its response
    /// is lost, suppress further creates until the draft is reconciled.
    fn begin_draft(
        &self,
        marker: &str,
        previous_release_id: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn before_upload(&self) -> impl Future<Output = Result<(), Error>> + Send;
    fn save(&self, draft: &Draft) -> impl Future<Output = Result<(), Error>> + Send;
    /// Atomically reauthorize and claim the one permitted activation.
    fn arm(&self, draft: &Draft) -> impl Future<Output = Result<(), Error>> + Send;
}

pub mod pages;
async fn response_json(req: reqwest::RequestBuilder) -> Result<serde_json::Value, Error> {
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
        return Ok(serde_json::json!({}));
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
}

fn validate_artifact(
    files: &std::collections::BTreeMap<String, Vec<u8>>,
    marker: &str,
    max_file_bytes: usize,
) -> Result<(), Error> {
    use serde_json::Value;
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
    let mut size = 0u64;
    for (name, bytes) in files {
        size += bytes.len() as u64;
        if bytes.len() > max_file_bytes
            || size > 512 * 1024 * 1024
            || !crate::probe::safe_path(name)
        {
            return Err(Error::InvalidArtifact);
        }
    }
    Ok(())
}
