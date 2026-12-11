//! Incremental verification of one exact, immutable physical receipt.
//! A verified EOF proves bytes only, never current source ownership or policy.
use crate::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::future::Future;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const RECEIPT: &str = "An exact original receipt and bounded byte allowance are required.";
const METADATA: &str = "Original stream does not match its physical receipt.";
const ALLOWANCE: &str = "Original stream exceeds its exact byte allowance.";
const INTEGRITY: &str = "Original bytes do not match their physical receipt.";

/// A caller-owned provider stream. `close` must synchronously release the body,
/// including before its first read, and be idempotent. Implementations must also
/// release resources when dropped during an in-flight read.
pub trait ObjectStream: Send {
    type Chunk: AsRef<[u8]> + Send;
    fn object(&self) -> &Value;
    fn next(&mut self) -> impl Future<Output = Result<Option<Self::Chunk>>> + Send;
    fn close(&mut self);
}

/// Produced only after the real stream reaches EOF with exact size and SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    pub checksum_sha256: String,
    pub size_bytes: u64,
}

/// Validate before opening the provider body. No provider I/O is performed here.
pub fn validate_receipt(expected: &Value, maximum_bytes: u64) -> Result<()> {
    let size = expected["byteLength"].as_f64();
    if maximum_bytes == 0
        || maximum_bytes > MAX_SAFE_INTEGER
        || !size.is_some_and(|n| n >= 1. && n.fract() == 0. && n <= maximum_bytes as f64)
        || !expected["versionId"]
            .as_str()
            .is_some_and(|v| !v.is_empty() && v != "null")
        || !expected["checksum"].as_str().is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return Err(RECEIPT.into());
    }
    Ok(())
}

/// Owns the actual stream until completion, failure, explicit close or drop.
/// Consumers can stage each yielded chunk directly to a private file. Only a
/// successful observed EOF creates an inspection; early close cannot do so.
pub struct VerifiedStream<S: ObjectStream> {
    stream: S,
    expected_size: u64,
    expected_checksum: String,
    size: u64,
    hash: Sha256,
    closed: bool,
    inspection: Option<Inspection>,
}
impl<S: ObjectStream> VerifiedStream<S> {
    pub fn new(mut stream: S, expected: &Value, maximum_bytes: u64) -> Result<Self> {
        if let Err(error) = validate_receipt(expected, maximum_bytes) {
            stream.close();
            return Err(error);
        }
        let object = stream.object();
        if [
            "bucket",
            "key",
            "versionId",
            "contentType",
            "byteLength",
            "scope",
        ]
        .iter()
        .any(|key| {
            if *key == "byteLength" {
                object[*key].as_f64() != expected[*key].as_f64()
            } else {
                object.get(*key) != expected.get(*key)
            }
        }) || object
            .get("checksum")
            .is_some_and(|checksum| checksum != &expected["checksum"])
        {
            stream.close();
            return Err(METADATA.into());
        }
        Ok(Self {
            stream,
            expected_size: expected["byteLength"].as_f64().unwrap() as u64,
            expected_checksum: expected["checksum"].as_str().unwrap().into(),
            size: 0,
            hash: Sha256::new(),
            closed: false,
            inspection: None,
        })
    }
    pub fn object(&self) -> &Value {
        self.stream.object()
    }
    pub fn inspection(&self) -> Option<&Inspection> {
        self.inspection.as_ref()
    }
    pub fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.stream.close();
        }
    }
    pub async fn next(&mut self) -> Result<Option<S::Chunk>> {
        if self.inspection.is_some() {
            return Ok(None);
        }
        if self.closed {
            return Err("Original stream is closed before verified completion.".into());
        }
        let next = match self.stream.next().await {
            Ok(next) => next,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        match next {
            Some(chunk) => {
                let bytes = chunk.as_ref();
                if bytes.len() as u64 > self.expected_size - self.size {
                    self.close();
                    return Err(ALLOWANCE.into());
                }
                self.size += bytes.len() as u64;
                self.hash.update(bytes);
                Ok(Some(chunk))
            }
            None => {
                self.close();
                let checksum: String = self
                    .hash
                    .clone()
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                if self.size != self.expected_size || checksum != self.expected_checksum {
                    return Err(INTEGRITY.into());
                }
                self.inspection = Some(Inspection {
                    checksum_sha256: checksum,
                    size_bytes: self.size,
                });
                Ok(None)
            }
        }
    }
}
impl<S: ObjectStream> Drop for VerifiedStream<S> {
    fn drop(&mut self) {
        self.close();
    }
}

pub async fn inspect<S: ObjectStream>(
    stream: S,
    expected: &Value,
    maximum_bytes: u64,
) -> Result<Inspection> {
    let mut stream = VerifiedStream::new(stream, expected, maximum_bytes)?;
    while stream.next().await?.is_some() {}
    Ok(stream.inspection().unwrap().clone())
}

#[cfg(test)]
mod tests;
