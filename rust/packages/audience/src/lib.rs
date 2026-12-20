//! Decision functions for the existing audience record formats. The caller
//! authenticates the actor, reads a single Creator's scoped records and
//! commits the conditional changes before releasing a reply or notification.
//! This crate performs no storage, transport or provider operations.
#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;

pub mod mailing;
pub mod photography;

/// Messages are fixed text and never contain a submitted address or token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Error {
    pub status: u16,
    pub message: &'static str,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for Error {}
const fn error(status: u16, message: &'static str) -> Error {
    Error { status, message }
}

const UNAVAILABLE: Error = error(503, "Audience data is unavailable.");
const HOUR: i64 = 3_600_000;
const MINUTE: i64 = 60_000;
const MAX_SAFE: u64 = 9_007_199_254_740_991;

/// Sensitive, transient delivery material. Persist an encrypted outbox
/// entry in the same transaction when delivery is required. Never log it.
pub struct Notice {
    pub email: String,
    pub subject: &'static str,
    pub message: String,
}

/// A proposed compare-and-set. A conflict requires a fresh decision from
/// current authority and data. Never emit a response before the commit.
#[must_use]
pub struct Change<T, R> {
    pub expected_revision: u64,
    pub record: T,
    pub reply: R,
    pub notice: Option<Notice>,
}

fn next(revision: u64) -> Result<u64, Error> {
    if revision >= MAX_SAFE {
        return Err(UNAVAILABLE);
    }
    Ok(revision + 1)
}
fn digest(input: &str) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for b in Sha256::digest(input.as_bytes()) {
        write!(output, "{b:02x}").expect("write to memory");
    }
    output
}
fn matches_secret(expected: &str, actual: &str) -> bool {
    !expected.is_empty() && bool::from(expected.as_bytes().ct_eq(actual.as_bytes()))
}
fn token() -> Result<String, Error> {
    let mut bytes = [0; 32];
    OsRng.try_fill_bytes(&mut bytes).map_err(|_| UNAVAILABLE)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn whitespace(c: char) -> bool {
    // ECMAScript WhiteSpace and LineTerminator include BOM but exclude NEL.
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}
pub fn email(value: &Value) -> Result<String, Error> {
    let text = value.as_str().unwrap_or_default().trim_matches(whitespace);
    let bad = error(422, "Enter a valid email address.");
    if text.len() > 4 * 254 || text.contains(whitespace) {
        return Err(bad);
    }
    let normalized = text.to_lowercase();
    let (name, domain) = normalized.split_once('@').ok_or(bad)?;
    if name.is_empty()
        || domain.contains('@')
        || normalized.encode_utf16().count() > 254
        || !domain
            .match_indices('.')
            .any(|(i, _)| i > 0 && i + 1 < domain.len())
    {
        return Err(bad);
    }
    Ok(normalized)
}

fn iso(ms: i64) -> Result<String, Error> {
    let value = OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .map_err(|_| UNAVAILABLE)?;
    if !(0..=9999).contains(&value.year()) {
        return Err(UNAVAILABLE);
    }
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second(),
        value.millisecond()
    ))
}
fn deadline(now: i64, period: i64) -> Result<i64, Error> {
    let end = now.checked_add(period).ok_or(UNAVAILABLE)?;
    if end.unsigned_abs() > MAX_SAFE {
        return Err(UNAVAILABLE);
    }
    Ok(end)
}

/// Encode a CSV cell with quoted line breaks and formula protection.
pub fn csv_field(value: &str) -> String {
    let prefix = if value
        .trim_start_matches(whitespace)
        .starts_with(['=', '+', '@', '-'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}
