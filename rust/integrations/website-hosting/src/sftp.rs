//! Protocol for pre-approved, dedicated SFTP roots. The host supplies a
//! pinned, authenticated connection and a durable single-writer journal.
use crate::{Error, probe};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;

const MARKER: &str = "ubeeq-release.json";
const OWNER: &str = "ubeeq-owner.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Pointer,
    InPlace,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Link,
}
pub struct Target<'a> {
    pub root: &'a str,
    pub account: &'a str,
    pub hostname: &'a str,
    pub port: u16,
    pub remote_id: &'a str,
    pub owner: &'a str,
    pub mode: Mode,
    pub active_release: Option<&'a str>,
    pub staging_protected: bool,
    pub retained_assets_mapping: bool,
}
pub struct Artifact<'a> {
    pub digest: &'a str,
    pub marker: &'a str,
    pub files: &'a BTreeMap<String, Vec<u8>>,
}
pub struct Attempt<'a> {
    pub id: &'a str,
    pub generation: u64,
    /// A trusted list from this target's retained active artifact. Never a remote listing.
    pub managed: &'a [String],
}
/// The implementation must use lstat, enforce read limits, and fail closed
/// on transport errors. None means a definitive missing path only.
pub trait Session: Sync {
    /// Only return true for an atomic replacement primitive. In-place mode
    /// can promote a verified staging file with two guarded operations.
    fn atomic_replace(&self) -> bool {
        true
    }
    fn stat(&self, path: &str) -> impl Future<Output = Result<Option<Kind>, Error>> + Send;
    fn realpath(&self, path: &str) -> impl Future<Output = Result<String, Error>> + Send;
    fn read(&self, path: &str, limit: usize)
    -> impl Future<Output = Result<Vec<u8>, Error>> + Send;
    fn readlink(&self, path: &str) -> impl Future<Output = Result<String, Error>> + Send;
    fn empty(&self, path: &str) -> impl Future<Output = Result<bool, Error>> + Send;
    fn apply(&self, change: Change<'_>) -> impl Future<Output = Result<(), Error>> + Send;
}
/// Create and Link must fail if the path already exists. Replace must be
/// atomic. Never guess whether a lost rename succeeded.
pub enum Change<'a> {
    Mkdir(&'a str),
    Create(&'a str, &'a [u8]),
    Link(&'a str, &'a str),
    Rename {
        from: &'a str,
        to: &'a str,
        replace: bool,
    },
    Remove(&'a str),
}
pub trait Journal: Sync {
    /// Reserve activation once, bound to the target, attempt and release ID.
    fn arm(
        &self,
        attempt: &Attempt<'_>,
        release: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    /// Reauthorize the lease, scope and generation for every mutation.
    fn guard(&self) -> impl Future<Output = Result<(), Error>> + Send;
}
fn hash(value: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(value) {
        write!(out, "{b:02x}").unwrap();
    }
    out
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn retained(file: &str) -> bool {
    file.strip_prefix("assets/")
        .and_then(|p| p.split_once('.'))
        .is_some_and(|(h, ext)| {
            digest(h)
                && !ext.is_empty()
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
fn safe(file: &str) -> bool {
    probe::safe_path(file)
        && !file.split('/').any(|s| s == OWNER || s.contains(".ubeeq-"))
        && !matches!(file.split('/').next(), Some("current" | "releases"))
}
fn validate(a: &Attempt<'_>, artifact: Option<&Artifact<'_>>) -> Result<(), Error> {
    if a.id.is_empty()
        || a.generation == 0
        || a.managed.len() > 20000
        || !a.managed.iter().all(|p| safe(p))
    {
        return Err(Error::InvalidArtifact);
    }
    if let Some(r) = artifact {
        if !digest(r.digest) || !r.files.keys().all(|p| safe(p)) {
            return Err(Error::InvalidArtifact);
        }
        crate::validate_artifact(r.files, r.marker, 128 * 1024 * 1024)?;
    }
    Ok(())
}
fn validate_target(t: &Target<'_>) -> Result<(), Error> {
    if t.account.is_empty()
        || t.hostname.is_empty()
        || t.port == 0
        || !digest(t.owner)
        || !t.root.strip_prefix('/').is_some_and(probe::safe_path)
        || t.remote_id
            != hash(serde_json::json!([t.account, t.hostname, t.port, t.root]).to_string())
        || (t.mode == Mode::Pointer && !(t.staging_protected && t.retained_assets_mapping))
    {
        return Err(Error::InvalidTarget);
    }
    Ok(())
}
async fn owned(s: &impl Session, t: &Target<'_>) -> Result<(), Error> {
    validate_target(t)?;
    if t.mode == Mode::Pointer && !s.atomic_replace() {
        return Err(Error::Rejected);
    }
    let owner = format!("{}/{OWNER}", t.root);
    if s.stat(t.root).await? != Some(Kind::Directory)
        || s.realpath(t.root).await? != t.root
        || s.stat(&owner).await? != Some(Kind::File)
        || s.read(&owner, t.owner.len()).await? != t.owner.as_bytes()
    {
        return Err(Error::InvalidTarget);
    }
    Ok(())
}
async fn mutate(s: &impl Session, j: &impl Journal, c: Change<'_>) -> Result<(), Error> {
    j.guard().await?;
    s.apply(c).await
}
/// Validate each component before touching a child. A read-only walk never
/// creates directories, even when reconciling interrupted removal.
async fn file(s: &impl Session, root: &str, name: &str) -> Result<(String, bool), Error> {
    if !probe::safe_path(name) {
        return Err(Error::InvalidArtifact);
    }
    let mut parent = root.to_owned();
    let path = format!("{root}/{name}");
    if let Some((dirs, _)) = name.rsplit_once('/') {
        for part in dirs.split('/') {
            parent.push('/');
            parent.push_str(part);
            match s.stat(&parent).await? {
                Some(Kind::Directory) => {}
                None => return Ok((path, false)),
                _ => return Err(Error::InvalidTarget),
            }
        }
    }
    let exists = match s.stat(&path).await? {
        None => false,
        Some(Kind::File) => true,
        _ => return Err(Error::InvalidTarget),
    };
    Ok((path, exists))
}
async fn ensure_file(
    s: &impl Session,
    j: &impl Journal,
    root: &str,
    name: &str,
) -> Result<(String, bool), Error> {
    if !probe::safe_path(name) {
        return Err(Error::InvalidArtifact);
    }
    let mut parent = root.to_owned();
    if let Some((dirs, _)) = name.rsplit_once('/') {
        for part in dirs.split('/') {
            parent.push('/');
            parent.push_str(part);
            match s.stat(&parent).await? {
                Some(Kind::Directory) => {}
                None => mutate(s, j, Change::Mkdir(&parent)).await?,
                _ => return Err(Error::InvalidTarget),
            }
        }
    }
    file(s, root, name).await
}
async fn current(s: &impl Session, t: &Target<'_>) -> Result<Option<String>, Error> {
    let path = format!("{}/current", t.root);
    match s.stat(&path).await? {
        None => Ok(None),
        Some(Kind::Link) => Ok(Some(s.readlink(&path).await?)),
        _ => Err(Error::InvalidTarget),
    }
}
async fn check_pointer(s: &impl Session, t: &Target<'_>) -> Result<(), Error> {
    let previous = current(s, t).await?;
    if let Some(active) = t.active_release {
        if !digest(active)
            && !active
                .strip_prefix("disabled-")
                .is_some_and(|x| x.parse::<u64>().is_ok_and(|n| n > 0))
        {
            return Err(Error::InvalidTarget);
        }
        let expected = if active.starts_with("disabled-") {
            active.to_owned()
        } else {
            format!("releases/{active}")
        };
        if previous.as_deref() != Some(&expected) {
            return Err(Error::Drift);
        }
    } else if previous.is_some() {
        return Err(Error::Drift);
    }
    Ok(())
}
async fn point(
    s: &impl Session,
    j: &impl Journal,
    t: &Target<'_>,
    a: &Attempt<'_>,
    link: &str,
) -> Result<(), Error> {
    let tmp = format!("{}/.current-{}", t.root, &hash(a.id)[..24]);
    mutate(s, j, Change::Link(link, &tmp)).await?;
    check_pointer(s, t).await?;
    mutate(
        s,
        j,
        Change::Rename {
            from: &tmp,
            to: &format!("{}/current", t.root),
            replace: true,
        },
    )
    .await
}
async fn remove(
    s: &impl Session,
    j: &impl Journal,
    t: &Target<'_>,
    name: &str,
) -> Result<(), Error> {
    let (path, exists) = file(s, t.root, name).await?;
    if exists {
        mutate(s, j, Change::Remove(&path)).await?
    }
    Ok(())
}
async fn install(
    s: &impl Session,
    j: &impl Journal,
    t: &Target<'_>,
    a: &Attempt<'_>,
    name: &str,
    bytes: &[u8],
    staging: Option<&str>,
) -> Result<(), Error> {
    let (path, exists) = ensure_file(s, j, t.root, name).await?;
    if exists && retained(name) {
        if s.read(&path, bytes.len()).await? != bytes {
            return Err(Error::Drift);
        }
        return Ok(());
    }
    let tmp = if let Some(release) = staging {
        let tag = hash(serde_json::json!([a.id, name]).to_string());
        let (tmp, exists) = file(s, t.root, &format!("{release}/.asset-{}", &tag[..32])).await?;
        if exists {
            return Err(Error::Drift);
        }
        tmp
    } else {
        format!("{path}.ubeeq-{}", &hash(a.id)[..16])
    };
    mutate(s, j, Change::Create(&tmp, bytes)).await?;
    let replace = exists && s.atomic_replace();
    if exists && !replace {
        // Never infer rename failure from a lost response. Decide the
        // non-atomic path from negotiated capabilities before any rename.
        if t.mode != Mode::InPlace
            || s.stat(&tmp).await? != Some(Kind::File)
            || s.read(&tmp, bytes.len()).await? != bytes
        {
            return Err(Error::Drift);
        }
        owned(s, t).await?;
        remove(s, j, t, name).await?;
    }
    mutate(
        s,
        j,
        Change::Rename {
            from: &tmp,
            to: &path,
            replace,
        },
    )
    .await
}
/// Publish or roll back using an immutable retained artifact. An error after
/// arm requires read-only reconciliation, never another activation.
pub async fn publish(
    s: &impl Session,
    j: &impl Journal,
    t: &Target<'_>,
    a: &Attempt<'_>,
    r: &Artifact<'_>,
) -> Result<(), Error> {
    validate(a, Some(r))?;
    owned(s, t).await?;
    if t.mode == Mode::Pointer {
        check_pointer(s, t).await?;
        let release = format!("releases/{}", r.digest);
        for (name, bytes) in r.files {
            let (path, exists) = ensure_file(s, j, t.root, &format!("{release}/{name}")).await?;
            if exists {
                if s.read(&path, bytes.len()).await? != *bytes {
                    return Err(Error::Drift);
                }
            } else {
                mutate(s, j, Change::Create(&path, bytes)).await?
            }
        }
        owned(s, t).await?;
        check_pointer(s, t).await?;
        j.arm(a, r.digest).await?;
        for (name, bytes) in r.files.iter().filter(|(p, _)| retained(p)) {
            let (path, exists) = file(s, t.root, &format!("{release}/{name}")).await?;
            if !exists || s.read(&path, bytes.len()).await? != *bytes {
                return Err(Error::Drift);
            }
            install(s, j, t, a, name, bytes, Some(&release)).await?;
        }
        point(s, j, t, a, &release).await
    } else {
        j.arm(a, r.digest).await?;
        for assets in [true, false] {
            for (name, bytes) in r.files {
                if name != MARKER && name.starts_with("assets/") == assets {
                    install(s, j, t, a, name, bytes, None).await?
                }
            }
        }
        for name in a.managed {
            if !r.files.contains_key(name) && !retained(name) {
                remove(s, j, t, name).await?
            }
        }
        install(s, j, t, a, MARKER, &r.files[MARKER], None).await
    }
}
pub async fn unpublish(
    s: &impl Session,
    j: &impl Journal,
    t: &Target<'_>,
    a: &Attempt<'_>,
) -> Result<(), Error> {
    validate(a, None)?;
    owned(s, t).await?;
    let id = format!("disabled-{}", a.generation);
    if t.mode == Mode::Pointer {
        check_pointer(s, t).await?;
        let path = format!("{}/{id}", t.root);
        match s.stat(&path).await? {
            None => mutate(s, j, Change::Mkdir(&path)).await?,
            Some(Kind::Directory) if s.empty(&path).await? => {}
            _ => return Err(Error::Drift),
        }
        j.arm(a, &id).await?;
        point(s, j, t, a, &id).await
    } else {
        if a.managed.is_empty() {
            return Err(Error::InvalidArtifact);
        }
        j.arm(a, &id).await?;
        for name in a.managed {
            remove(s, j, t, name).await?
        }
        Ok(())
    }
}
/// Only match the exact generation or release. No remote writes on recovery.
pub async fn reconcile(
    s: &impl Session,
    t: &Target<'_>,
    a: &Attempt<'_>,
    artifact: Option<&Artifact<'_>>,
) -> Result<bool, Error> {
    validate(a, artifact)?;
    owned(s, t).await?;
    if let Some(r) = artifact {
        let prefix = if t.mode == Mode::Pointer {
            let link = format!("releases/{}", r.digest);
            if current(s, t).await?.as_deref() != Some(&link) {
                return Ok(false);
            }
            format!("{link}/")
        } else {
            String::new()
        };
        for (name, bytes) in r.files {
            if t.mode == Mode::Pointer && retained(name) {
                let (shared, exists) = file(s, t.root, name).await?;
                if !exists || s.read(&shared, bytes.len()).await? != *bytes {
                    return Ok(false);
                }
            }
            let (path, exists) = file(s, t.root, &format!("{prefix}{name}")).await?;
            if !exists || s.read(&path, bytes.len()).await? != *bytes {
                return Ok(false);
            }
        }
        if t.mode == Mode::InPlace {
            for name in a.managed {
                if !r.files.contains_key(name) && !retained(name) && file(s, t.root, name).await?.1
                {
                    return Ok(false);
                }
            }
        } else if current(s, t).await?.as_deref() != Some(&format!("releases/{}", r.digest)) {
            return Ok(false);
        }
        return Ok(true);
    }
    if t.mode == Mode::Pointer {
        let id = format!("disabled-{}", a.generation);
        let path = format!("{}/{id}", t.root);
        return Ok(current(s, t).await?.as_deref() == Some(&id)
            && s.stat(&path).await? == Some(Kind::Directory)
            && s.empty(&path).await?);
    }
    for name in a.managed {
        if file(s, t.root, name).await?.1 {
            return Ok(false);
        }
    }
    Ok(!a.managed.is_empty())
}

pub mod transport;
