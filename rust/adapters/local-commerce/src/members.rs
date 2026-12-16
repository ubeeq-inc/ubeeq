//! Compatible with SqliteCommerceStore's encryptedMemberAccount envelope.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::json;
use ubeeq_commerce::member::{self, Authority, Config, Repository};

pub(super) struct Cipher(LessSafeKey);
impl Cipher {
    pub(super) fn new(secret: &str) -> Result<Self> {
        if secret.encode_utf16().count() < 32 {
            return Err(Error::AccountUnavailable);
        }
        let mut digest = digest::Context::new(&digest::SHA256);
        digest.update(b"commerce-payload:");
        digest.update(secret.as_bytes());
        let key = UnboundKey::new(&aead::AES_256_GCM, digest.finish().as_ref())
            .map_err(|_| Error::Storage)?;
        Ok(Self(LessSafeKey::new(key)))
    }

    fn seal(&self, raw: &str) -> Result<String> {
        let mut iv = [0u8; 12];
        SystemRandom::new()
            .fill(&mut iv)
            .map_err(|_| Error::Storage)?;
        let mut bytes = raw.as_bytes().to_vec();
        let tag = self
            .0
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut bytes)
            .map_err(|_| Error::Storage)?;
        let envelope = json!({"v":1,"iv":STANDARD.encode(iv),"tag":STANDARD.encode(tag.as_ref()),"ciphertext":STANDARD.encode(bytes)});
        Ok(envelope.to_string())
    }

    fn open(&self, sealed: &str) -> Result<String> {
        let envelope: Value = serde_json::from_str(sealed).map_err(|_| Error::InvalidRecord)?;
        if envelope["v"] != 1 {
            return Err(Error::InvalidRecord);
        }
        let decode = |key: &str| {
            STANDARD
                .decode(text(&envelope, key)?)
                .map_err(|_| Error::InvalidRecord)
        };
        let nonce =
            Nonce::try_assume_unique_for_key(&decode("iv")?).map_err(|_| Error::InvalidRecord)?;
        let mut bytes = decode("ciphertext")?;
        let tag = decode("tag")?;
        if tag.len() != aead::AES_256_GCM.tag_len() {
            return Err(Error::InvalidRecord);
        }
        bytes.extend(tag);
        let plaintext = self
            .0
            .open_in_place(nonce, Aad::empty(), &mut bytes)
            .map_err(|_| Error::Storage)?;
        String::from_utf8(plaintext.to_vec()).map_err(|_| Error::InvalidRecord)
    }
}
impl Local<'_> {
    fn cipher(&self) -> Result<&Cipher> {
        self.members.ok_or(Error::AccountUnavailable)
    }
    pub(super) fn encode(&self, kind: &str, row: &Value) -> Result<String> {
        if kind == "memberAccount" {
            return Ok(
                json!({"encryptedMemberAccount":self.cipher()?.seal(&row.to_string())?})
                    .to_string(),
            );
        }
        if kind == "event" && !row["payload"].is_null() {
            let mut record = row.clone();
            record["payload"] = json!(self.cipher()?.seal(&text(row, "payload")?)?);
            return Ok(record.to_string());
        }
        Ok(row.to_string())
    }
    pub(super) fn decode(&self, kind: &str, mut row: Value) -> Result<Value> {
        if kind == "memberAccount" {
            if let Some(sealed) = row.get("encryptedMemberAccount") {
                let plain = self
                    .cipher()?
                    .open(sealed.as_str().ok_or(Error::InvalidRecord)?)?;
                return serde_json::from_str(&plain).map_err(|_| Error::InvalidRecord);
            }
        } else if kind == "event" && !row["payload"].is_null() {
            row["payload"] = json!(self.cipher()?.open(&text(&row, "payload")?)?);
        }
        Ok(row)
    }
}

struct Store<'a> {
    db: &'a mut Connection,
    deployment: &'a str,
    cipher: Cipher,
}
impl Repository for Store<'_> {
    type Tx<'a> = Local<'a>;
    fn transaction<T>(&mut self, operation: impl FnOnce(&Self::Tx<'_>) -> Result<T>) -> Result<T> {
        atomic(self.db, self.deployment, |local| {
            operation(&Local {
                members: Some(&self.cipher),
                ..*local
            })
        })
    }
}

/// Resolve the Commerce identity using the existing local database and
/// the same deployment encryption secret used by the local adapter.
pub fn resolve_member(
    db: &mut Connection,
    deployment: &str,
    secret: &str,
    authority: &mut impl Authority,
    config: &Config<'_>,
    user: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<String> {
    let mut store = Store {
        db,
        deployment,
        cipher: Cipher::new(secret)?,
    };
    member::resolve(&mut store, authority, config, user, clock)
}

use member::session::{self, SessionAuthority};

impl session::customer_profile::Erasure for Local<'_> {
    fn remove_ephemeral(
        &self,
        record: session::customer_profile::Ephemeral,
        id: &str,
    ) -> Result<()> {
        self.remove_temporary(record.kind(), id)
    }
}

#[cfg(feature = "access")]
impl ubeeq_commerce::queue::maintenance::Store for Local<'_> {
    fn remove_counter(
        &self,
        expired: &ubeeq_commerce::queue::maintenance::ExpiredCounter,
    ) -> Result<()> {
        self.remove_temporary("rate", expired.verify(self)?)
    }
}

impl Local<'_> {
    fn remove_temporary(&self, kind: &str, id: &str) -> Result<()> {
        self.db
            .execute(
                "DELETE FROM commerce_records WHERE deployment=? AND kind=? AND id=?",
                params![self.deployment, kind, id],
            )
            .map_err(storage)?;
        self.db
            .execute(
                "DELETE FROM commerce_uniques WHERE deployment=? AND kind=? AND record_id=?",
                params![self.deployment, kind, id],
            )
            .map_err(storage)?;
        Ok(())
    }
}
impl session::Revocation for Local<'_> {
    fn remove_session(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM commerce_records WHERE deployment=? AND kind='session' AND id=? AND environment='live'",params![self.deployment,id]).map_err(storage)?;
        Ok(())
    }
}

pub fn revoke_session(db: &mut Connection, deployment: &str, credential: &str) -> Result<()> {
    atomic(db, deployment, |tx| session::revoke(tx, credential))
}

pub fn customer_subject(
    db: &mut Connection,
    deployment: &str,
    credential: &str,
    clock: impl FnOnce() -> OffsetDateTime,
) -> Result<Option<String>> {
    atomic(db, deployment, |tx| {
        session::customer_subject(tx, credential, clock())
    })
}

pub fn resolve_auth(
    db: &mut Connection,
    deployment: &str,
    secret: &str,
    authority: &mut impl SessionAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Option<Value>> {
    let mut store = Store {
        db,
        deployment,
        cipher: Cipher::new(secret)?,
    };
    session::resolve_auth(&mut store, authority, config, credential, clock)
}

/// Separate the Commerce token key from the database encryption key.
pub struct SessionKeys<'a> {
    pub encryption: &'a str,
    pub token: &'a str,
}

pub fn issue_local_session(
    db: &mut Connection,
    deployment: &str,
    keys: SessionKeys<'_>,
    authority: &mut impl session::LocalAuthority,
    config: &Config<'_>,
    credential: &str,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Value> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ring::hmac;
    if keys.token.encode_utf16().count() < 32 {
        return Err(Error::AccountUnavailable);
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, keys.token.as_bytes());
    let mut store = Store {
        db,
        deployment,
        cipher: Cipher::new(keys.encryption)?,
    };
    session::issue_local(&mut store, authority, config, credential, clock, |bytes| {
        URL_SAFE_NO_PAD.encode(hmac::sign(&key, bytes).as_ref())
    })
}

use session::credentials::{PasswordAuthority, Passwords, RateKeys};

/// Scoped local password API. Supply the same keys and rate names as the
/// rest of the deployment. Use a distinct SDK connection for authority.
pub struct PasswordAccounts<'a, A> {
    pub db: &'a mut Connection,
    pub deployment: &'a str,
    pub keys: SessionKeys<'a>,
    pub authority: &'a mut A,
    pub config: &'a Config<'a>,
    pub rates: RateKeys<'a>,
}

impl<A: PasswordAuthority> PasswordAccounts<'_, A> {
    pub fn sign_in(
        self,
        address: &str,
        password: &str,
        clock: impl Fn() -> OffsetDateTime,
    ) -> Result<Value> {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use ring::hmac;
        if self.keys.token.encode_utf16().count() < 32 {
            return Err(Error::AccountUnavailable);
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.keys.token.as_bytes());
        let mut store = Store {
            db: self.db,
            deployment: self.deployment,
            cipher: Cipher::new(self.keys.encryption)?,
        };
        Passwords {
            repo: &mut store,
            authority: self.authority,
            config: self.config,
            rates: self.rates,
        }
        .sign_in(address, password, clock, |bytes| {
            URL_SAFE_NO_PAD.encode(hmac::sign(&key, bytes).as_ref())
        })
    }
    pub fn update(
        self,
        credential: &str,
        previous: Option<&str>,
        next: &str,
        clock: impl Fn() -> OffsetDateTime,
    ) -> Result<Value> {
        let mut store = Store {
            db: self.db,
            deployment: self.deployment,
            cipher: Cipher::new(self.keys.encryption)?,
        };
        Passwords {
            repo: &mut store,
            authority: self.authority,
            config: self.config,
            rates: self.rates,
        }
        .update(credential, previous, next, clock)
    }
}

impl<A: PasswordAuthority> PasswordAccounts<'_, A> {
    /// Handle one request under the host's operation guard. Supply the
    /// deployment's existing rate action key for the trusted network source.
    pub fn handle(
        self,
        request: session::AccountRequest<'_>,
        source_rate_key: &str,
        clock: impl Fn() -> OffsetDateTime,
    ) -> Result<Value> {
        use session::AccountRequest::*;
        match request {
            SignOut { credential } => {
                revoke_session(self.db, self.deployment, credential)?;
                Ok(json!({"signedOut":true}))
            }
            Read { credential } => {
                let mut store = Store {
                    db: self.db,
                    deployment: self.deployment,
                    cipher: Cipher::new(self.keys.encryption)?,
                };
                session::account_for_session(
                    &mut store,
                    self.authority,
                    self.config,
                    credential,
                    clock,
                )
            }
            SignIn {
                source,
                email,
                password,
            } => {
                let mut store = Store {
                    db: self.db,
                    deployment: self.deployment,
                    cipher: Cipher::new(self.keys.encryption)?,
                };
                session::credentials::login_source_limit(
                    &mut store,
                    source_rate_key,
                    source,
                    &clock,
                )?;
                self.sign_in(
                    email.ok_or(Error::InvalidCredentials)?,
                    password.ok_or(Error::InvalidCredentials)?,
                    clock,
                )
            }
            SetPassword {
                credential,
                password,
            } => self.update(credential, None, password.unwrap_or_default(), clock),
            ChangePassword {
                credential,
                current: Some(previous),
                next,
            } => self.update(credential, Some(previous), next.unwrap_or_default(), clock),
            ChangePassword {
                credential,
                current: None,
                ..
            } => {
                // Preserve the authentication check before reporting a malformed change.
                resolve_auth(
                    self.db,
                    self.deployment,
                    self.keys.encryption,
                    self.authority,
                    self.config,
                    credential,
                    clock,
                )?
                .ok_or(Error::AuthenticationRequired)?;
                Err(Error::PasswordRequirements)
            }
        }
    }
}

/// Supply the authenticated actor from the local host and the database encryption key.
pub fn customer_profile(
    db: &mut Connection,
    deployment: &str,
    secret: &str,
    config: &Config<'_>,
    actor: session::recovery::Actor<'_>,
    operation: session::customer_profile::Operation,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<session::customer_profile::Response> {
    let mut store = Store {
        db,
        deployment,
        cipher: Cipher::new(secret)?,
    };
    session::customer_profile::execute(&mut store, config, actor, operation, clock)
}

#[cfg(feature = "access")]
pub fn customer_library(
    db: &mut Connection,
    deployment: &str,
    secret: &str,
    config: &Config<'_>,
    actor: session::recovery::Actor<'_>,
    view: session::library::View,
    source: &mut impl super::CollectionSource,
    clock: impl Fn() -> OffsetDateTime,
) -> Result<Value> {
    let mut store = Store {
        db,
        deployment,
        cipher: Cipher::new(secret)?,
    };
    session::library::read(&mut store, config, actor, view, source, clock)
}

#[cfg(all(test, feature = "access"))]
mod subscription;

#[cfg(all(test, feature = "access"))]
mod submission;

#[cfg(all(test, feature = "access"))]
mod storefront;

#[cfg(all(test, feature = "access"))]
mod management;

#[cfg(all(test, feature = "access"))]
mod discord;
