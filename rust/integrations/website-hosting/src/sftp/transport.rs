//! Key-only SSH transport. The installation resolves and approves the
//! endpoint. Connect directly to that IP so DNS cannot change the destination.
use super::{Change, Error, Kind, Mode, Session, Target};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use russh::{
    client,
    keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use russh_sftp::{
    client::{RawSftpSession, error::Error as WireError},
    protocol::{FileAttributes, FileType, Name, OpenFlags, StatusCode},
};
use std::{
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};

pub trait AuthorizeHost: Sync {
    fn authorize(
        &self,
        hostname: &str,
        port: u16,
    ) -> impl Future<Output = Result<IpAddr, Error>> + Send;
}
pub struct Credential<'a> {
    pub username: &'a str,
    pub private_key: &'a str,
    pub passphrase: Option<&'a str>,
}

struct Pinned {
    fingerprint: String,
    openssh: Arc<AtomicBool>,
}
impl client::Handler for Pinned {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            return Ok(false);
        };
        Ok(key.fingerprint(HashAlg::Sha256).to_string() == self.fingerprint)
    }
    async fn channel_open_confirmation(
        &mut self,
        _: russh::ChannelId,
        _: u32,
        _: u32,
        session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let ident = session.remote_sshid();
        self.openssh.store(
            ident.starts_with(b"SSH-2.0-OpenSSH") || ident.starts_with(b"SSH-2.0-dropbear"),
            Ordering::Release,
        );
        Ok(())
    }
}

pub struct Connection {
    wire: RawSftpSession,
    ssh: client::Handle<Pinned>,
    posix: bool,
    openssh: bool,
    root: String,
    remote_id: String,
}

fn unknown<T>(_: T) -> Error {
    Error::Unknown
}
fn one(mut names: Name) -> Result<String, Error> {
    if names.files.len() != 1 {
        return Err(Error::InvalidResponse);
    }
    Ok(names.files.remove(0).filename)
}

pub async fn connect(
    t: &Target<'_>,
    fingerprint: &str,
    credential: Credential<'_>,
    policy: &impl AuthorizeHost,
) -> Result<Connection, Error> {
    super::validate_target(t)?;
    if !fingerprint
        .strip_prefix("SHA256:")
        .is_some_and(|s| s.len() == 43 && STANDARD_NO_PAD.decode(s).is_ok_and(|v| v.len() == 32))
        || credential.username.is_empty()
        || credential.private_key.len() > 128 * 1024
    {
        return Err(Error::InvalidTarget);
    }
    timeout(Duration::from_secs(15), async {
        let ip = policy.authorize(t.hostname, t.port).await?;
        let key = keys::decode_secret_key(credential.private_key, credential.passphrase)
            .map_err(|_| Error::MissingAuthorization)?;
        let stream = TcpStream::connect((ip, t.port)).await.map_err(unknown)?;
        let config = client::Config {
            keepalive_interval: Some(Duration::from_secs(10)),
            keepalive_max: 2,
            ..Default::default()
        };
        let openssh = Arc::new(AtomicBool::new(false));
        let handler = Pinned {
            fingerprint: fingerprint.into(),
            openssh: openssh.clone(),
        };
        let mut ssh = client::connect_stream(Arc::new(config), stream, handler)
            .await
            .map_err(|_| Error::InvalidTarget)?;
        let alg = ssh
            .best_supported_rsa_hash()
            .await
            .map_err(unknown)?
            .flatten();
        let auth = ssh
            .authenticate_publickey(
                credential.username,
                PrivateKeyWithHashAlg::new(Arc::new(key), alg),
            )
            .await
            .map_err(|_| Error::MissingAuthorization)?;
        if !auth.success() {
            return Err(Error::MissingAuthorization);
        }
        let channel = ssh.channel_open_session().await.map_err(unknown)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(unknown)?;
        let wire = RawSftpSession::new(channel.into_stream());
        let version = wire.init().await.map_err(unknown)?;
        let posix = version
            .extensions
            .get("posix-rename@openssh.com")
            .is_some_and(|v| v == "1");
        if version.version != 3 || (t.mode == Mode::Pointer && !posix) {
            return Err(Error::Rejected);
        }
        Ok(Connection {
            wire,
            ssh,
            posix,
            openssh: openssh.load(Ordering::Acquire),
            root: t.root.into(),
            remote_id: t.remote_id.into(),
        })
    })
    .await
    .map_err(unknown)?
}
const CHUNK: usize = 32768;
impl Connection {
    /// Check ownership and actual link replacement before publication. Use a
    /// fresh nonce per probe. A prior interrupted probe must never be reused.
    pub async fn validate(
        &self,
        target: &Target<'_>,
        journal: &impl super::Journal,
        nonce: &str,
    ) -> Result<(), Error> {
        if target.remote_id != self.remote_id || nonce.is_empty() {
            return Err(Error::InvalidTarget);
        }
        super::owned(self, target).await?;
        if target.mode == Mode::InPlace {
            return Ok(());
        }
        let area = format!("{}/.ubeeq-probe-{}", self.root, super::hash(nonce));
        if self.stat(&area).await?.is_some() {
            return Err(Error::Drift);
        }
        super::mutate(self, journal, Change::Mkdir(&area)).await?;
        let a = format!("{area}/a");
        let b = format!("{area}/b");
        let result = async {
            super::mutate(self, journal, Change::Link("first", &a)).await?;
            super::mutate(self, journal, Change::Link("second", &b)).await?;
            super::mutate(
                self,
                journal,
                Change::Rename {
                    from: &a,
                    to: &b,
                    replace: true,
                },
            )
            .await?;
            if self.readlink(&b).await? != "first" || self.stat(&a).await?.is_some() {
                return Err(Error::Rejected);
            }
            Ok(())
        }
        .await;
        // Only remove identifiable links in this operation's directory.
        if self.stat(&area).await? != Some(Kind::Directory) {
            return Err(Error::Drift);
        }
        for path in [&a, &b] {
            match self.stat(path).await? {
                None => {}
                Some(Kind::Link)
                    if matches!(self.readlink(path).await?.as_str(), "first" | "second") =>
                {
                    super::mutate(self, journal, Change::Remove(path)).await?
                }
                _ => return Err(Error::Drift),
            }
        }
        journal.guard().await?;
        self.bounded(async { self.wire.rmdir(area).await.map(|_| ()).map_err(unknown) })
            .await?;
        result
    }

    pub async fn close(self) -> Result<(), Error> {
        self.wire.close_session().map_err(unknown)?;
        timeout(
            Duration::from_secs(5),
            self.ssh
                .disconnect(russh::Disconnect::ByApplication, "", ""),
        )
        .await
        .map_err(unknown)?
        .map_err(unknown)
    }
    fn scoped(&self, p: &str) -> Result<(), Error> {
        if p == self.root
            || p.strip_prefix(&self.root)
                .and_then(|v| v.strip_prefix('/'))
                .is_some_and(crate::probe::safe_path)
        {
            Ok(())
        } else {
            Err(Error::InvalidTarget)
        }
    }
    async fn bounded<T>(&self, f: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
        match timeout(Duration::from_secs(30), f).await {
            Ok(result) => result,
            Err(_) => {
                let _ = self.wire.close_session();
                Err(Error::Unknown)
            }
        }
    }
    async fn upload(&self, p: &str, data: &[u8]) -> Result<(), Error> {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o640);
        let handle = self
            .wire
            .open(
                p,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                attrs,
            )
            .await
            .map_err(unknown)?
            .handle;
        let result = async {
            for (index, chunk) in data.chunks(CHUNK).enumerate() {
                self.wire
                    .write(handle.clone(), (index * CHUNK) as u64, chunk.to_vec())
                    .await
                    .map_err(unknown)?;
            }
            Ok(())
        }
        .await;
        self.wire.close(handle).await.map_err(unknown)?;
        result
    }
}
impl Session for Connection {
    fn atomic_replace(&self) -> bool {
        self.posix
    }
    async fn stat(&self, path: &str) -> Result<Option<Kind>, Error> {
        self.scoped(path)?;
        self.bounded(async {
            match self.wire.lstat(path).await {
                Ok(reply) => Ok(Some(match reply.attrs.file_type() {
                    FileType::Dir => Kind::Directory,
                    FileType::File => Kind::File,
                    FileType::Symlink => Kind::Link,
                    _ => return Err(Error::InvalidTarget),
                })),
                Err(WireError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
                Err(_) => Err(Error::Unknown),
            }
        })
        .await
    }
    async fn realpath(&self, path: &str) -> Result<String, Error> {
        self.scoped(path)?;
        self.bounded(async { one(self.wire.realpath(path).await.map_err(unknown)?) })
            .await
    }
    async fn readlink(&self, path: &str) -> Result<String, Error> {
        self.scoped(path)?;
        self.bounded(async { one(self.wire.readlink(path).await.map_err(unknown)?) })
            .await
    }
    async fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, Error> {
        self.scoped(path)?;
        let limit = limit.min(128 * 1024 * 1024);
        self.bounded(async {
            let h = self
                .wire
                .open(path, OpenFlags::READ, FileAttributes::empty())
                .await
                .map_err(unknown)?
                .handle;
            let result = async {
                let mut bytes = Vec::new();
                loop {
                    let len = CHUNK.min(limit + 1 - bytes.len());
                    match self
                        .wire
                        .read(h.clone(), bytes.len() as u64, len as u32)
                        .await
                    {
                        Ok(chunk)
                            if !chunk.data.is_empty()
                                && chunk.data.len() <= len
                                && bytes.len() + chunk.data.len() <= limit =>
                        {
                            bytes.extend(chunk.data)
                        }
                        Ok(_) => return Err(Error::InvalidResponse),
                        Err(WireError::Status(s)) if s.status_code == StatusCode::Eof => {
                            return Ok(bytes);
                        }
                        Err(_) => return Err(Error::Unknown),
                    }
                }
            }
            .await;
            self.wire.close(h).await.map_err(unknown)?;
            result
        })
        .await
    }
    async fn empty(&self, path: &str) -> Result<bool, Error> {
        self.scoped(path)?;
        self.bounded(async {
            let h = self.wire.opendir(path).await.map_err(unknown)?.handle;
            let result = loop {
                match self.wire.readdir(h.clone()).await {
                    Ok(names) if names.files.is_empty() => break Err(Error::InvalidResponse),
                    Ok(names) => {
                        if names
                            .files
                            .iter()
                            .any(|f| !matches!(f.filename.as_str(), "." | ".."))
                        {
                            break Ok(false);
                        }
                    }
                    Err(WireError::Status(s)) if s.status_code == StatusCode::Eof => {
                        break Ok(true);
                    }
                    Err(_) => break Err(Error::Unknown),
                }
            };
            self.wire.close(h).await.map_err(unknown)?;
            result
        })
        .await
    }
    async fn apply(&self, change: Change<'_>) -> Result<(), Error> {
        self.bounded(async {
            match change {
                Change::Mkdir(p) => {
                    self.scoped(p)?;
                    self.wire.mkdir(p, FileAttributes::empty()).await
                }
                Change::Create(p, b) => {
                    self.scoped(p)?;
                    return self.upload(p, b).await;
                }
                Change::Link(link, p) => {
                    self.scoped(p)?;
                    if !crate::probe::safe_path(link) {
                        return Err(Error::InvalidTarget);
                    }
                    // OpenSSH reverses the SFTP v3 linkpath and targetpath fields.
                    if self.openssh {
                        self.wire.symlink(link, p).await
                    } else {
                        self.wire.symlink(p, link).await
                    }
                }
                Change::Rename { from, to, replace } => {
                    self.scoped(from)?;
                    self.scoped(to)?;
                    if replace {
                        if !self.posix {
                            return Err(Error::Rejected);
                        }
                        self.wire.posix_rename(from, to).await
                    } else {
                        self.wire.rename(from, to).await
                    }
                }
                Change::Remove(p) => {
                    self.scoped(p)?;
                    self.wire.remove(p).await
                }
            }
            .map(|_| ())
            .map_err(unknown)
        })
        .await
    }
}
