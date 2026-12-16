//! The v1 credential envelope used by the integration adapters.
//!
//! Hosts own key generation, isolation, selection and rotation. Callers
//! must authorize the surrounding record and bind it to the right account
//! before opening an envelope. The v1 format has no associated metadata.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as URL};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{borrow::Cow, fmt};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    KeyLength,
    InvalidEnvelope,
    SealFailed,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::KeyLength => "Credential envelopes require a 32-byte key.",
            Self::InvalidEnvelope => {
                "Credential envelope is invalid or could not be authenticated."
            }
            Self::SealFailed => "Credential envelope could not be created.",
        })
    }
}
impl std::error::Error for Error {}
use Error::{InvalidEnvelope, SealFailed};

/// An opaque instance owned by the host. Deliberately has no Debug,
/// Display, serialization or clone implementation.
pub struct Key(Zeroizing<[u8; 32]>);

impl Key {
    pub fn new(bytes: &[u8]) -> Result<Self, Error> {
        let mut key = Zeroizing::new([0u8; 32]);
        if bytes.len() != key.len() {
            return Err(Error::KeyLength);
        }
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    fn aead(&self) -> LessSafeKey {
        let key = UnboundKey::new(&AES_256_GCM, self.0.as_ref()).expect("fixed AES-256 key size");
        LessSafeKey::new(key)
    }

    /// Each call obtains a fresh 96-bit nonce from the operating system.
    pub fn seal(&self, plaintext: &str) -> Result<String, Error> {
        let mut iv = [0u8; 12];
        SystemRandom::new().fill(&mut iv).map_err(|_| SealFailed)?;
        let mut bytes = Zeroizing::new(plaintext.as_bytes().to_vec());
        let tag = self
            .aead()
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(iv),
                Aad::empty(),
                bytes.as_mut_slice(),
            )
            .map_err(|_| SealFailed)?;
        Ok(format!(
            "v1.{}.{}.{}",
            URL.encode(iv),
            URL.encode(tag.as_ref()),
            URL.encode(bytes.as_slice())
        ))
    }

    /// Only call the consumer after authentication. Its input borrows a
    /// temporary buffer that is cleared on return. Any data explicitly
    /// copied by the consumer must be protected by that consumer.
    pub fn open_with<T>(
        &self,
        envelope: &str,
        consume: impl FnOnce(&str) -> T,
    ) -> Result<T, Error> {
        let mut parts = envelope.split('.');
        if parts.next() != Some("v1") {
            return Err(InvalidEnvelope);
        }
        let iv = parts.next().ok_or(InvalidEnvelope)?;
        let tag = parts.next().ok_or(InvalidEnvelope)?;
        let body = parts.next().ok_or(InvalidEnvelope)?;
        if parts.next().is_some() || iv.len() != 16 || tag.len() != 22 {
            return Err(InvalidEnvelope);
        }
        let iv: [u8; 12] = URL
            .decode(iv)
            .map_err(|_| InvalidEnvelope)?
            .try_into()
            .map_err(|_| InvalidEnvelope)?;
        let tag: [u8; 16] = URL
            .decode(tag)
            .map_err(|_| InvalidEnvelope)?
            .try_into()
            .map_err(|_| InvalidEnvelope)?;
        // Strict unpadded base64url also rejects nonzero trailing bits.
        let mut bytes = Zeroizing::new(URL.decode(body).map_err(|_| InvalidEnvelope)?);
        bytes.extend_from_slice(&tag);
        let plaintext = self
            .aead()
            .open_in_place(
                Nonce::assume_unique_for_key(iv),
                Aad::empty(),
                bytes.as_mut_slice(),
            )
            .map_err(|_| InvalidEnvelope)?;
        // The original decoder uses UTF-8 replacement semantics.
        Ok(match String::from_utf8_lossy(plaintext) {
            Cow::Borrowed(s) => consume(s),
            Cow::Owned(s) => consume(&Zeroizing::new(s)),
        })
    }
}
#[cfg(test)]
mod tests;
