//! Admission and recovery of retained source uploads with durable, scoped host adapters.
//! Provider capabilities and private object receipts never become job output.
pub mod admission;
mod cleanup;
pub mod completion;
pub mod finalization;
mod lifecycle;
pub use lifecycle::{Originals, Recovery, Seal, UploadStore, purge_cancelled, recover};
mod journal;
mod removal;
mod repair;
mod settlement;
pub use cleanup::{
    Cleanup, CleanupStore, RETRY_MESSAGE, cleanup_due, cleanup_jobs, cleanup_records, run_cleanup,
};
pub use journal::{Phase, Session};
pub use removal::{Absence, OwnedAssetVersion, Removal};
pub use repair::{Repair, RepairPage, RepairStore, repair_page, repair_turn};
pub use settlement::{PhysicalWrite, Settlement};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Scope,
    InvalidRecord,
    Conflict,
    Unavailable,
    AccountingPending,
    Uncertain,
}
pub type Result<T> = std::result::Result<T, Error>;

/// All five identities and the private bucket come from the bound host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope<'a> {
    pub instance: &'a str,
    pub tenant: &'a str,
    pub creator: &'a str,
    pub cell: &'a str,
    pub region: &'a str,
    pub bucket: &'a str,
}

const NS: &str = "runtime-source-file-upload";
const MAX_SAFE: u64 = 9_007_199_254_740_991;
fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::InvalidRecord)
}
fn natural(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n <= MAX_SAFE)
        .ok_or(Error::InvalidRecord)
}
fn segment(v: &str) -> bool {
    v.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(out, "{b:02x}").expect("writing to String");
    }
    out
}
fn valid_digest(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
fn evidence(value: &Value) -> String {
    fn canonical(v: &Value) -> Value {
        match v {
            Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
            Value::Object(m) => {
                let mut pairs = m.iter().collect::<Vec<_>>();
                pairs.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
                Value::Object(
                    pairs
                        .into_iter()
                        .map(|(k, v)| (k.clone(), canonical(v)))
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }
    digest(canonical(value).to_string().as_bytes())
}
fn instant(s: &str) -> Result<i64> {
    if s.len() != 24 || s.as_bytes()[10] != b'T' || s.as_bytes()[19] != b'.' || !s.ends_with('Z') {
        return Err(Error::InvalidRecord);
    }
    let stamp = OffsetDateTime::parse(s, &Rfc3339).map_err(|_| Error::InvalidRecord)?;
    let ms = (stamp.unix_timestamp_nanos() / 1_000_000) as i64;
    if iso(ms)? != s {
        return Err(Error::InvalidRecord);
    }
    Ok(ms)
}
fn iso(ms: i64) -> Result<String> {
    let d = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|_| Error::InvalidRecord)?;
    if !(0..=9999).contains(&d.year()) {
        return Err(Error::InvalidRecord);
    }
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        d.year(),
        d.month() as u8,
        d.day(),
        d.hour(),
        d.minute(),
        d.second(),
        d.millisecond()
    ))
}
impl Scope<'_> {
    pub fn validate(&self) -> Result<()> {
        if [
            self.instance,
            self.tenant,
            self.creator,
            self.cell,
            self.region,
            self.bucket,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || self.instance.encode_utf16().count() > 200
            || !segment(self.cell)
            || !segment(self.creator)
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub fn object_key(&self, file: &str) -> Result<String> {
        self.validate()?;
        if file.len() > 200 || !segment(file) {
            return Err(Error::Scope);
        }
        Ok(format!(
            "cells/{}/creators/{}/originals/instance-{}/{file}/source",
            self.cell,
            self.creator,
            evidence(&json!([self.instance]))
        ))
    }
    pub fn journal_id(&self, file: &str) -> Result<String> {
        self.object_key(file)?;
        Ok(format!(
            "source-upload-{}",
            evidence(&json!([
                self.instance,
                self.cell,
                self.tenant,
                self.creator,
                file
            ]))
        ))
    }
    pub fn cursor_id(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "source-upload-repair-{}",
            evidence(&json!([
                self.instance,
                self.cell,
                self.tenant,
                self.creator
            ]))
        ))
    }
}

#[cfg(test)]
mod tests;
