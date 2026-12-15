use crate::ports::{HostSecretPort, ManagedAppCredentials, SecretReference};
use crate::records::ScopeKey;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::RwLock;
use ubeeq_integration_contracts::{
    BoxFuture, IntegrationError, ProductCode, RequestId, TargetProviderSlug,
};
use zeroize::Zeroize;

pub const MAX_ENVELOPE_BYTES: usize = 64 * 1024;
const TAG_LEN: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CryptoError {
    pub code: &'static str,
    pub message: String,
}

impl CryptoError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn into_integration_error(self, request_id: RequestId) -> IntegrationError {
        IntegrationError::forbidden(self.code, self.message, request_id)
    }
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for CryptoError {}

/// Encrypts `plaintext` into `"v1.<iv_12B_b64url>.<tag_16B_b64url>.<ct_b64url>"` using AES-256-GCM.
pub fn encrypt_v1_envelope(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<String, CryptoError> {
    let rng = SystemRandom::new();
    let mut iv = [0u8; NONCE_LEN];
    rng.fill(&mut iv)
        .map_err(|_| CryptoError::new("CRYPTO_RNG_FAILED", "CSPRNG fill failed"))?;

    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| CryptoError::new("CRYPTO_KEY_INVALID", "Invalid AES-256-GCM key"))?;
    let sealing_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(iv);

    let mut in_out = plaintext.to_vec();
    let tag = sealing_key
        .seal_in_place_separate_tag(nonce, Aad::from(aad), &mut in_out)
        .map_err(|_| CryptoError::new("CRYPTO_SEAL_FAILED", "AES-256-GCM seal failed"))?;

    let envelope = format!(
        "v1.{}.{}.{}",
        URL_SAFE_NO_PAD.encode(iv),
        URL_SAFE_NO_PAD.encode(tag.as_ref()),
        URL_SAFE_NO_PAD.encode(&in_out)
    );
    in_out.zeroize();

    if envelope.len() > MAX_ENVELOPE_BYTES {
        return Err(CryptoError::new(
            "CRYPTO_ENVELOPE_TOO_LARGE",
            "Encrypted envelope exceeds 64 KiB limit",
        ));
    }
    Ok(envelope)
}

/// Decrypts `"v1.<iv_12B_b64url>.<tag_16B_b64url>.<ct_b64url>"` using AES-256-GCM.
pub fn decrypt_v1_envelope(
    key: &[u8; 32],
    aad: &[u8],
    envelope: &str,
) -> Result<Vec<u8>, CryptoError> {
    if envelope.len() > MAX_ENVELOPE_BYTES {
        return Err(CryptoError::new(
            "CRYPTO_ENVELOPE_TOO_LARGE",
            "Encrypted envelope exceeds 64 KiB limit",
        ));
    }
    let parts: Vec<&str> = envelope.split('.').collect();
    if parts.len() != 4 || parts[0] != "v1" {
        return Err(CryptoError::new(
            "CRYPTO_ENVELOPE_FORMAT",
            "Envelope must have format v1.<iv>.<tag>.<ciphertext>",
        ));
    }

    let iv_bytes = URL_SAFE_NO_PAD
        .decode(parts[1])
        .map_err(|_| CryptoError::new("CRYPTO_BAD_IV", "Invalid base64url IV"))?;
    if iv_bytes.len() != NONCE_LEN {
        return Err(CryptoError::new("CRYPTO_BAD_IV", "IV must be 12 bytes"));
    }
    let mut iv = [0u8; NONCE_LEN];
    iv.copy_from_slice(&iv_bytes);

    let tag_bytes = URL_SAFE_NO_PAD
        .decode(parts[2])
        .map_err(|_| CryptoError::new("CRYPTO_BAD_TAG", "Invalid base64url tag"))?;
    if tag_bytes.len() != TAG_LEN {
        return Err(CryptoError::new("CRYPTO_BAD_TAG", "Tag must be 16 bytes"));
    }

    let ciphertext = URL_SAFE_NO_PAD
        .decode(parts[3])
        .map_err(|_| CryptoError::new("CRYPTO_BAD_CIPHERTEXT", "Invalid base64url ciphertext"))?;

    let mut combined = Vec::with_capacity(ciphertext.len() + TAG_LEN);
    combined.extend_from_slice(&ciphertext);
    combined.extend_from_slice(&tag_bytes);

    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| CryptoError::new("CRYPTO_KEY_INVALID", "Invalid AES-256-GCM key"))?;
    let opening_key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(iv);

    let plaintext = opening_key
        .open_in_place(nonce, Aad::from(aad), &mut combined)
        .map_err(|_| CryptoError::new("CRYPTO_AUTH_FAILED", "Envelope authentication failed"))?;

    Ok(plaintext.to_vec())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: u8 = u8::from(a.len() != b.len());
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

pub fn verify_hmac_sha256(secret: &[u8], payload: &[u8], expected_sig: &[u8]) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    hmac::verify(&key, payload, expected_sig).is_ok()
}

pub fn sign_hmac_sha256(secret: &[u8], payload: &[u8]) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    hmac::sign(&key, payload).as_ref().to_vec()
}

pub fn generate_random_token_b64url(num_bytes: usize) -> Result<String, CryptoError> {
    let rng = SystemRandom::new();
    let mut buf = vec![0u8; num_bytes];
    rng.fill(&mut buf)
        .map_err(|_| CryptoError::new("CRYPTO_RNG_FAILED", "CSPRNG fill failed"))?;
    let out = URL_SAFE_NO_PAD.encode(&buf);
    buf.zeroize();
    Ok(out)
}

pub fn generate_pkce_verifier() -> Result<String, CryptoError> {
    generate_random_token_b64url(32)
}

pub fn compute_pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn array_index(key: &str) -> Option<u32> {
    let n = key.parse::<u32>().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

fn write_canonical_json(value: &Value, out: &mut String) -> Result<(), CryptoError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&i) {
                    out.push_str(ryu_js::Buffer::new().format(i as f64));
                } else {
                    out.push_str(&i.to_string());
                }
            } else if let Some(u) = n.as_u64() {
                if u <= 9_007_199_254_740_991 {
                    out.push_str(ryu_js::Buffer::new().format(u as f64));
                } else {
                    out.push_str(&u.to_string());
                }
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(CryptoError::new(
                        "CANONICAL_JSON_NON_FINITE",
                        "Non-finite JSON number cannot be canonicalized",
                    ));
                }
                out.push_str(ryu_js::Buffer::new().format(f));
            } else {
                return Err(CryptoError::new(
                    "CANONICAL_JSON_NUMBER",
                    "Unsupported JSON number",
                ));
            }
        }
        Value::String(s) => {
            let serialized = serde_json::to_string(s)
                .map_err(|e| CryptoError::new("CANONICAL_JSON_STRING", e.to_string()))?;
            out.push_str(&serialized);
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx != 0 {
                    out.push(',');
                }
                write_canonical_json(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| match (array_index(a), array_index(b)) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.encode_utf16().cmp(b.encode_utf16()),
            });
            out.push('{');
            for (idx, k) in keys.into_iter().enumerate() {
                if idx != 0 {
                    out.push(',');
                }
                let serialized_key = serde_json::to_string(k)
                    .map_err(|e| CryptoError::new("CANONICAL_JSON_KEY", e.to_string()))?;
                out.push_str(&serialized_key);
                out.push(':');
                write_canonical_json(&map[k], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// Canonical JSON SHA-256 hex digest matching `ubeeq-runtime-contracts::identity::fingerprint`
/// (ECMAScript `ryu-js` number formatting + array index + UTF-16 key ordering).
pub fn canonical_json_sha256(value: &Value) -> Result<String, CryptoError> {
    let mut text = String::new();
    write_canonical_json(value, &mut text)?;
    Ok(sha256_hex(text.as_bytes()))
}

const MAX_REDACTION_DEPTH: usize = 16;

const SENSITIVE_FIELDS: &[&str] = &[
    "access_token",
    "refresh_token",
    "client_secret",
    "token_secret",
    "oauth_token",
    "oauth_token_secret",
    "api_key",
    "x-api-key",
    "api-key",
    "x_api_key",
    "authorization",
    "proxy-authorization",
    "x-authorization",
    "webhook_secret",
    "credential_secret",
    "accessToken",
    "refreshToken",
    "clientSecret",
    "tokenSecret",
    "oauthToken",
    "oauthTokenSecret",
    "apiKey",
    "webhookSecret",
    "credentialSecret",
    "token",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    /// Raw text / log lines / top-level JSON / bare escaped-JSON fragments.
    TopLevel,
    /// Unescaped payload extracted from a JSON `"..."` string (depth >= 1).
    InsideJsonString,
    /// Unescaped payload extracted from a structural `'...'` string (e.g., `{'msg': '...'}`).
    InsideSingleQuotedString,
}

#[derive(Debug, Clone)]
struct TextEdit {
    start: usize,
    end: usize,
    replacement: String,
    preserve_trailing_sq_escape: bool,
    paired_dq_open: Option<usize>,
    from_unclosed_quote: bool,
}

/// Maps UTF-8 byte offsets in `unescaped` back to UTF-8 char-boundary offsets in `raw`.
#[derive(Debug, Clone)]
enum SpanMap {
    /// Zero-copy fast path when `raw` contains no `\`.
    Identity,
    /// Strictly non-decreasing `(unescaped_byte_offset, raw_byte_offset)` pairs covering `[0..len]`.
    Mapped(Vec<(usize, usize)>),
}

impl SpanMap {
    fn map_range(&self, u_start: usize, u_end: usize) -> (usize, usize) {
        match self {
            Self::Identity => (u_start, u_end),
            Self::Mapped(entries) => (Self::lookup(entries, u_start), Self::lookup(entries, u_end)),
        }
    }

    fn lookup(entries: &[(usize, usize)], u_pos: usize) -> usize {
        match entries.binary_search_by_key(&u_pos, |&(u, _)| u) {
            Ok(idx) => entries[idx].1,
            Err(idx) => entries[idx.saturating_sub(1)].1,
        }
    }
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    s[idx..]
        .chars()
        .next()
        .map(|c| idx + c.len_utf8())
        .unwrap_or(s.len())
}

fn prev_char(s: &str, pos: usize) -> Option<char> {
    s[..pos].chars().next_back()
}

fn parse_u16_hex(bytes: &[u8]) -> Option<u16> {
    if bytes.len() != 4 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let hex = std::str::from_utf8(bytes).ok()?;
    u16::from_str_radix(hex, 16).ok()
}

fn prev_boundary_char(s: &str, pos: usize) -> Option<char> {
    let bytes = s.as_bytes();
    if pos >= 12
        && &bytes[pos - 12..pos - 10] == b"\\u"
        && &bytes[pos - 6..pos - 4] == b"\\u"
        && count_trailing_bs(&bytes[..pos - 12]).is_multiple_of(2)
        && let (Some(hi), Some(lo)) = (
            parse_u16_hex(&bytes[pos - 10..pos - 6]),
            parse_u16_hex(&bytes[pos - 4..pos]),
        )
        && (0xD800..=0xDBFF).contains(&hi)
        && (0xDC00..=0xDFFF).contains(&lo)
        && let Some(ch) =
            char::from_u32(0x10000 + (((u32::from(hi) - 0xD800) << 10) | (u32::from(lo) - 0xDC00)))
    {
        return Some(ch);
    }
    if pos >= 6
        && &bytes[pos - 6..pos - 4] == b"\\u"
        && count_trailing_bs(&bytes[..pos - 6]).is_multiple_of(2)
        && let Some(code) = parse_u16_hex(&bytes[pos - 4..pos])
    {
        return Some(char::from_u32(u32::from(code)).unwrap_or('\u{FFFD}'));
    }
    prev_char(s, pos)
}

fn is_sensitive_field(key: &str) -> bool {
    SENSITIVE_FIELDS.iter().any(|f| key.eq_ignore_ascii_case(f))
}

fn is_b64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn unescape_json_with_spans(raw: &str) -> (std::borrow::Cow<'_, str>, SpanMap) {
    if !raw.contains('\\') {
        return (std::borrow::Cow::Borrowed(raw), SpanMap::Identity);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut entries = Vec::with_capacity(raw.len() + 1);
    entries.push((0usize, 0usize));

    let mut i = 0usize;
    while i < raw.len() {
        if bytes[i] != b'\\' {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            entries.push((out.len(), i));
            continue;
        }
        if i + 1 >= raw.len() {
            out.push('\\');
            i += 1;
            entries.push((out.len(), i));
            break;
        }
        match bytes[i + 1] {
            b'"' => {
                out.push('"');
                i += 2;
                entries.push((out.len(), i));
            }
            b'\\' => {
                out.push('\\');
                i += 2;
                entries.push((out.len(), i));
            }
            b'/' => {
                out.push('/');
                i += 2;
                entries.push((out.len(), i));
            }
            b'b' => {
                out.push('\x08');
                i += 2;
                entries.push((out.len(), i));
            }
            b'f' => {
                out.push('\x0c');
                i += 2;
                entries.push((out.len(), i));
            }
            b'n' => {
                out.push('\n');
                i += 2;
                entries.push((out.len(), i));
            }
            b'r' => {
                out.push('\r');
                i += 2;
                entries.push((out.len(), i));
            }
            b't' => {
                out.push('\t');
                i += 2;
                entries.push((out.len(), i));
            }
            b'u' => {
                if let Some(hex) = raw.get(i + 2..i + 6)
                    && hex.bytes().all(|b| b.is_ascii_hexdigit())
                    && let Ok(code) = u16::from_str_radix(hex, 16)
                {
                    if (0xD800..=0xDBFF).contains(&code)
                        && raw.get(i + 6..i + 8) == Some("\\u")
                        && let Some(lo_hex) = raw.get(i + 8..i + 12)
                        && lo_hex.bytes().all(|b| b.is_ascii_hexdigit())
                        && let Ok(lo) = u16::from_str_radix(lo_hex, 16)
                        && (0xDC00..=0xDFFF).contains(&lo)
                        && let Some(ch) = char::from_u32(
                            0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(lo) - 0xDC00)),
                        )
                    {
                        out.push(ch);
                        i += 12;
                        entries.push((out.len(), i));
                        continue;
                    }
                    if let Some(ch) = char::from_u32(u32::from(code)) {
                        out.push(ch);
                        i += 6;
                        entries.push((out.len(), i));
                        continue;
                    }
                }
                out.push('\\');
                entries.push((out.len(), i + 1));
                i += 1;
            }
            _ => {
                out.push('\\');
                entries.push((out.len(), i + 1));
                i += 1;
            }
        }
    }

    (std::borrow::Cow::Owned(out), SpanMap::Mapped(entries))
}

fn unescape_single_with_spans(raw: &str) -> (std::borrow::Cow<'_, str>, SpanMap) {
    if !raw.contains('\\') {
        return (std::borrow::Cow::Borrowed(raw), SpanMap::Identity);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut entries = Vec::with_capacity(raw.len() + 1);
    entries.push((0usize, 0usize));

    let mut i = 0usize;
    while i < raw.len() {
        if bytes[i] != b'\\' {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            entries.push((out.len(), i));
            continue;
        }
        if i + 1 >= raw.len() {
            out.push('\\');
            i += 1;
            entries.push((out.len(), i));
            break;
        }
        match bytes[i + 1] {
            b'\'' => {
                out.push('\'');
                i += 2;
                entries.push((out.len(), i));
            }
            b'\\' => {
                out.push('\\');
                i += 2;
                entries.push((out.len(), i));
            }
            b'n' => {
                out.push('\n');
                i += 2;
                entries.push((out.len(), i));
            }
            b'r' => {
                out.push('\r');
                i += 2;
                entries.push((out.len(), i));
            }
            b't' => {
                out.push('\t');
                i += 2;
                entries.push((out.len(), i));
            }
            _ => {
                out.push('\\');
                entries.push((out.len(), i + 1));
                i += 1;
            }
        }
    }

    (std::borrow::Cow::Owned(out), SpanMap::Mapped(entries))
}

fn json_escape_fragment(s: &str, mode: ScanMode) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match (mode, ch) {
            (ScanMode::InsideJsonString, '"') => out.push_str("\\\""),
            (ScanMode::InsideSingleQuotedString, '\'') => out.push_str("\\'"),
            (_, '\\') => out.push_str("\\\\"),
            (_, '\n') => out.push_str("\\n"),
            (_, '\r') => out.push_str("\\r"),
            (_, '\t') => out.push_str("\\t"),
            (ScanMode::InsideJsonString, c) if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(&mut out, "\\u{:04x}", c as u32);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn apply_edits(input: &str, edits: &[TextEdit]) -> String {
    if edits.is_empty() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    for edit in edits {
        if edit.start < cursor || edit.end > input.len() || edit.start > edit.end {
            continue;
        }
        out.push_str(&input[cursor..edit.start]);
        out.push_str(&edit.replacement);
        cursor = edit.end;
    }
    out.push_str(&input[cursor..]);
    out
}

fn find_closed_quote_end(
    s: &str,
    inner_start: usize,
    q: u8,
    allow_newlines: bool,
) -> Option<usize> {
    let qchar = char::from(q);
    let mut backslashes = 0usize;
    for (rel, ch) in s[inner_start..].char_indices() {
        if !allow_newlines && (ch == '\n' || ch == '\r') {
            return None;
        }
        if ch == qchar && backslashes.is_multiple_of(2) {
            return Some(inner_start + rel);
        }
        if ch == '\\' {
            backslashes += 1;
        } else {
            backslashes = 0;
        }
    }
    None
}

fn is_bare_escaped_end_delimiter(s: &str, after: usize) -> bool {
    match s[after..].chars().next() {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, '\n' | '\r' | ',' | '}' | ']' | ')'),
    }
}

fn find_closed_bare_escaped_end(
    s: &str,
    inner_start: usize,
    q: u8,
    allow_newlines: bool,
) -> Option<usize> {
    let qchar = char::from(q);
    let mut backslashes = 0usize;
    for (rel, ch) in s[inner_start..].char_indices() {
        if !allow_newlines && (ch == '\n' || ch == '\r') {
            return None;
        }
        if ch == qchar && !backslashes.is_multiple_of(2) {
            let after = inner_start + rel + 1;
            if backslashes == 1 || is_bare_escaped_end_delimiter(s, after) {
                return Some(inner_start + rel - 1);
            }
        }
        if ch == '\\' {
            backslashes += 1;
        } else {
            backslashes = 0;
        }
    }
    None
}

#[derive(Debug, Clone, Copy, Default)]
struct BareCloserCursor {
    scanned_from: usize,
    line_end: usize,
    next_closer: Option<usize>,
    reject_standalone: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct PositiveCloserCache {
    scanned_from: usize,
    match_pos: usize,
    valid: bool,
    allow_newlines: bool,
}

#[derive(Debug, Clone, Default)]
struct BareBlockerCursor {
    scanned_from: usize,
    scanned_until: usize,
    line_end: usize,
    next_blocker: usize,
    found_blocker: bool,
    max_skipped_end: usize,
    skipped_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Default)]
struct UnescBlockerMemo {
    base_start: usize,
    line_end: usize,
    raw_limit: usize,
    epoch: u32,
    memo: Vec<(u32, usize)>,
    prev_case_c: Option<(usize, usize)>,
    unesc_cache: Option<Box<BareLineCache>>,
}

#[derive(Debug, Clone, Default)]
struct BareLineCache {
    dq: BareCloserCursor,
    sq: BareCloserCursor,
    pos_dq: PositiveCloserCache,
    pos_sq: PositiveCloserCache,
    pos_bare_dq: PositiveCloserCache,
    pos_bare_sq: PositiveCloserCache,
    blocker_dq: BareBlockerCursor,
    blocker_sq: BareBlockerCursor,
    raw_blocker_dq: BareBlockerCursor,
    raw_blocker_sq: BareBlockerCursor,
    dq_fail_until: usize,
    sq_fail_until: usize,
    dq_cross_nl_reject_until: usize,
    bare_dq_fail_until: usize,
    bare_sq_fail_until: usize,
    unclosed_trunc_nl_brace: Option<(usize, usize, usize)>,
    unesc_dq: Option<(usize, usize, String, SpanMap)>,
    unesc_sq: Option<(usize, usize, String, SpanMap)>,
    unesc_memo_dq: UnescBlockerMemo,
    unesc_memo_sq: UnescBlockerMemo,
}

fn is_strictly_inside_skipped_span(spans: &[(usize, usize)], pos: usize) -> bool {
    let idx = spans.partition_point(|&(start, _)| start < pos);
    idx > 0 && pos < spans[idx - 1].1
}

fn is_covered_or_touched_by_skipped_span(spans: &[(usize, usize)], pos: usize) -> bool {
    let idx = spans.partition_point(|&(start, _)| start <= pos);
    idx > 0 && pos <= spans[idx - 1].1
}

fn is_single_quote_opener(s: &str, pos: usize, just_redacted_before_pos: bool) -> bool {
    !just_redacted_before_pos
        && !s[..pos].ends_with("[REDACTED]")
        && prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric())
}

fn is_skipped_unicode_escape(bytes: &[u8], pos: usize, limit: usize, mode: ScanMode) -> bool {
    pos + 6 <= limit
        && bytes[pos + 1] == b'u'
        && parse_u16_hex(&bytes[pos + 2..pos + 6]).is_some_and(|code| {
            (mode != ScanMode::TopLevel && (0xD800..=0xDFFF).contains(&code))
                || char::from_u32(u32::from(code)).is_some_and(|c| !c.is_alphanumeric() && c != '_')
        })
}

impl BareLineCache {
    fn find_closed_quote_cached(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        allow_newlines: bool,
    ) -> Option<usize> {
        let fail_until = if q == b'"' {
            self.dq_fail_until
        } else {
            self.sq_fail_until
        };
        if inner_start < fail_until {
            return None;
        }
        let pos_cache = if q == b'"' { self.pos_dq } else { self.pos_sq };
        if pos_cache.valid
            && pos_cache.allow_newlines == allow_newlines
            && inner_start >= pos_cache.scanned_from
            && inner_start < pos_cache.match_pos
            && (inner_start == pos_cache.scanned_from
                || s.as_bytes().get(inner_start - 1) != Some(&b'\\'))
        {
            return Some(pos_cache.match_pos);
        }
        let res = find_closed_quote_end(s, inner_start, q, allow_newlines);
        match res {
            Some(k) => {
                let slot = if q == b'"' {
                    &mut self.pos_dq
                } else {
                    &mut self.pos_sq
                };
                *slot = PositiveCloserCache {
                    scanned_from: inner_start,
                    match_pos: k,
                    valid: true,
                    allow_newlines,
                };
            }
            None => {
                let bound = if allow_newlines {
                    s.len()
                } else {
                    s[inner_start..]
                        .find(['\n', '\r'])
                        .map_or(s.len(), |r| inner_start + r)
                };
                if q == b'"' {
                    self.dq_fail_until = bound;
                } else {
                    self.sq_fail_until = bound;
                }
            }
        }
        res
    }

    fn note_cross_newline_quote_reject(
        &mut self,
        s: &str,
        inner_start: usize,
        v_end: usize,
        q: u8,
    ) {
        if let Some(rel) = s[inner_start..v_end].rfind(['\n', '\r']) {
            let bound = inner_start + rel + 1;
            let fail_until = if q == b'"' {
                self.dq_cross_nl_reject_until = self.dq_cross_nl_reject_until.max(bound);
                &mut self.dq_fail_until
            } else {
                &mut self.sq_fail_until
            };
            *fail_until = (*fail_until).max(bound);
        }
        let pos_cache = if q == b'"' {
            &mut self.pos_dq
        } else {
            &mut self.pos_sq
        };
        if pos_cache.valid && inner_start <= pos_cache.match_pos {
            pos_cache.valid = false;
        }
    }

    fn is_cross_nl_rejected_dq(&self, inner_start: usize) -> bool {
        inner_start < self.dq_cross_nl_reject_until
    }

    fn find_closed_bare_escaped_cached(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        allow_newlines: bool,
    ) -> Option<usize> {
        let fail_until = if q == b'"' {
            self.bare_dq_fail_until
        } else {
            self.bare_sq_fail_until
        };
        if inner_start < fail_until {
            return None;
        }
        let pos_cache = if q == b'"' {
            self.pos_bare_dq
        } else {
            self.pos_bare_sq
        };
        if pos_cache.valid
            && pos_cache.allow_newlines == allow_newlines
            && inner_start >= pos_cache.scanned_from
            && inner_start < pos_cache.match_pos
            && (inner_start == pos_cache.scanned_from
                || s.as_bytes().get(inner_start - 1) != Some(&b'\\'))
        {
            return Some(pos_cache.match_pos);
        }
        let res = find_closed_bare_escaped_end(s, inner_start, q, allow_newlines);
        match res {
            Some(k) => {
                let slot = if q == b'"' {
                    &mut self.pos_bare_dq
                } else {
                    &mut self.pos_bare_sq
                };
                *slot = PositiveCloserCache {
                    scanned_from: inner_start,
                    match_pos: k,
                    valid: true,
                    allow_newlines,
                };
            }
            None => {
                let bound = if allow_newlines {
                    s.len()
                } else {
                    s[inner_start..]
                        .find(['\n', '\r'])
                        .map_or(s.len(), |r| inner_start + r)
                };
                if q == b'"' {
                    self.bare_dq_fail_until = bound;
                } else {
                    self.bare_sq_fail_until = bound;
                }
            }
        }
        res
    }

    fn note_cross_newline_bare_reject(&mut self, s: &str, inner_start: usize, v_end: usize, q: u8) {
        if let Some(rel) = s[inner_start..v_end].rfind(['\n', '\r']) {
            let fail_until = if q == b'"' {
                &mut self.bare_dq_fail_until
            } else {
                &mut self.bare_sq_fail_until
            };
            *fail_until = (*fail_until).max(inner_start + rel + 1);
        }
        let pos_cache = if q == b'"' {
            &mut self.pos_bare_dq
        } else {
            &mut self.pos_bare_sq
        };
        if pos_cache.valid && inner_start <= pos_cache.match_pos {
            pos_cache.valid = false;
        }
    }

    fn next_strict_closer(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        allow_newlines: bool,
    ) -> Option<(usize, bool)> {
        let cursor = if q == b'"' {
            &mut self.dq
        } else {
            &mut self.sq
        };
        if cursor.line_end > 0
            && inner_start >= cursor.scanned_from
            && inner_start < cursor.line_end
            && cursor.next_closer.is_none_or(|k| inner_start <= k)
        {
            return cursor.next_closer.map(|k| (k, cursor.reject_standalone));
        }

        let line_end = if cursor.line_end > 0 && inner_start < cursor.line_end {
            cursor.line_end
        } else if allow_newlines {
            s.len()
        } else {
            s[inner_start..]
                .find(['\n', '\r'])
                .map_or(s.len(), |r| inner_start + r)
        };

        let bytes = s.as_bytes();
        let mut found = None;
        let mut i = inner_start;
        while i + 1 < line_end {
            if bytes[i] == b'\\' && bytes[i + 1] == q {
                let preceded_by_bs = i > inner_start && bytes[i - 1] == b'\\';
                if !preceded_by_bs {
                    found = Some(i);
                    break;
                }
                i += 2;
                continue;
            }
            i += 1;
        }

        let reject = found.is_some_and(|k| is_bare_key_colon_at(s, k, q, line_end, false));
        *cursor = BareCloserCursor {
            scanned_from: inner_start,
            line_end,
            next_closer: found,
            reject_standalone: reject,
        };
        found.map(|k| (k, reject))
    }

    #[allow(clippy::too_many_arguments)]
    fn next_blocker_raw(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        mode: ScanMode,
        depth: usize,
        limit: usize,
        mut raw_edits: Option<&mut Vec<TextEdit>>,
    ) -> (usize, bool, Vec<(usize, usize)>, usize) {
        let allow_newlines = mode != ScanMode::TopLevel;
        let mut skipped_spans = Vec::new();
        let mut just_redacted_at: Option<usize> = None;
        let mut rel = 0usize;
        let mut backslashes = 0usize;
        let mut blocker = limit + 1;
        let mut found_blocker = false;
        let mut max_skipped_end = 0usize;
        let bytes = s.as_bytes();

        while inner_start + rel < limit {
            let abs = inner_start + rel;
            let b = bytes[abs];
            let ch = s[abs..].chars().next().unwrap();

            if ch == '{' {
                blocker = abs;
                found_blocker = true;
                break;
            }
            if ch == '"' && backslashes.is_multiple_of(2) {
                blocker = abs;
                found_blocker = true;
                break;
            }
            if ch == '\''
                && backslashes.is_multiple_of(2)
                && is_single_quote_opener(s, abs, just_redacted_at == Some(abs))
            {
                blocker = abs;
                found_blocker = true;
                break;
            }

            if b == b'\\'
                && backslashes.is_multiple_of(2)
                && is_skipped_unicode_escape(bytes, abs, limit, mode)
            {
                rel += 6;
                backslashes = 0;
                continue;
            }

            if b == b'v'
                && let Some(v_end) = match_v1_envelope_end_impl(s, abs, mode, false)
            {
                max_skipped_end = max_skipped_end.max(v_end);
                let clamped_end = v_end.min(limit);
                if let Some(ref mut e) = raw_edits {
                    emit_edit_preserving_sq_escape(s, abs, clamped_end, "v1.[REDACTED]", e);
                }
                skipped_spans.push((abs, clamped_end));
                just_redacted_at = Some(v_end);
                rel = clamped_end.max(abs + 1) - inner_start;
                backslashes = 0;
                continue;
            }

            if let Some((tok_start, quoted_kv_delims)) =
                match_inline_secret_value_start(s, abs, allow_newlines)
            {
                if tok_start < limit {
                    let tb = bytes[tok_start];
                    if tb == b'"' || (tb == b'\'' && is_single_quote_opener(s, tok_start, false)) {
                        blocker = tok_start;
                        found_blocker = true;
                        break;
                    }
                    let bs = bytes[tok_start..]
                        .iter()
                        .take_while(|&&b| b == b'\\')
                        .count();
                    if bs >= 2
                        && bs.is_multiple_of(2)
                        && tok_start + bs < limit
                        && let Some(&quote) = bytes.get(tok_start + bs)
                        && (quote == b'"'
                            || (quote == b'\'' && is_single_quote_opener(s, tok_start + bs, false)))
                    {
                        blocker = tok_start + bs;
                        found_blocker = true;
                        break;
                    }
                    if !bs.is_multiple_of(2)
                        && tok_start + bs < limit
                        && let Some(&quote) = bytes.get(tok_start + bs)
                        && ((q == b'"' && quote == b'\'' && bs % 4 == 3)
                            || (q == b'"' && quote == b'"' && bs >= 5 && bs % 4 == 1)
                            || (q == b'\'' && quote == b'"' && bs % 4 == 3)
                            || (q == b'\'' && quote == b'\'' && bs >= 5 && bs % 4 == 1))
                    {
                        blocker = tok_start + bs;
                        found_blocker = true;
                        break;
                    }
                }
                let (next_abs, will_end_with_redacted, _) = redact_token_at_span(
                    s,
                    tok_start,
                    mode,
                    quoted_kv_delims,
                    depth,
                    Some(limit),
                    None,
                    self,
                    raw_edits.as_deref_mut(),
                );
                max_skipped_end = max_skipped_end.max(next_abs);
                let clamped_end = next_abs.min(limit);
                skipped_spans.push((abs, clamped_end));
                just_redacted_at = will_end_with_redacted.then_some(next_abs);
                rel = clamped_end.max(abs + 1) - inner_start;
                backslashes = 0;
                continue;
            }

            if b.is_ascii_alphanumeric() || b == b'_' {
                rel += 1;
                while inner_start + rel < limit
                    && (bytes[inner_start + rel].is_ascii_alphanumeric()
                        || bytes[inner_start + rel] == b'_')
                {
                    rel += 1;
                }
                backslashes = 0;
            } else {
                if ch == '\\' {
                    backslashes += 1;
                } else {
                    backslashes = 0;
                }
                rel += ch.len_utf8();
            }
        }

        (blocker, found_blocker, skipped_spans, max_skipped_end)
    }

    #[allow(clippy::too_many_arguments)]
    fn next_raw_blocker_info(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        mode: ScanMode,
        depth: usize,
        stop_at: usize,
        check_covered_pos: usize,
    ) -> (usize, bool, bool) {
        let allow_newlines = mode != ScanMode::TopLevel;
        let (cached_hit, prev_line_end) = {
            let cursor = if q == b'"' {
                &self.raw_blocker_dq
            } else {
                &self.raw_blocker_sq
            };
            let hit = if cursor.line_end > 0
                && inner_start >= cursor.scanned_from
                && inner_start < cursor.line_end
                && if cursor.found_blocker {
                    inner_start <= cursor.next_blocker
                } else {
                    inner_start < cursor.scanned_until && stop_at <= cursor.scanned_until
                }
                && (cursor.max_skipped_end <= stop_at.min(cursor.line_end)
                    || stop_at.min(cursor.line_end) == cursor.scanned_until)
                && !is_strictly_inside_skipped_span(&cursor.skipped_spans, inner_start)
            {
                let limit = stop_at.min(cursor.line_end);
                Some((
                    cursor.next_blocker,
                    cursor.max_skipped_end > limit,
                    is_covered_or_touched_by_skipped_span(&cursor.skipped_spans, check_covered_pos),
                ))
            } else {
                None
            };
            (hit, cursor.line_end)
        };
        if let Some(hit) = cached_hit {
            return hit;
        }

        let line_end = if prev_line_end > 0 && inner_start < prev_line_end {
            prev_line_end
        } else if allow_newlines {
            s.len()
        } else {
            s[inner_start..]
                .find(['\n', '\r'])
                .map_or(s.len(), |r| inner_start + r)
        };
        let limit = stop_at.min(line_end);
        let (blocker, found_blocker, skipped_spans, max_skipped_end) =
            self.next_blocker_raw(s, inner_start, q, mode, depth, limit, None);
        let covered = is_covered_or_touched_by_skipped_span(&skipped_spans, check_covered_pos);
        let crossed_limit = max_skipped_end > limit;
        let cursor = if q == b'"' {
            &mut self.raw_blocker_dq
        } else {
            &mut self.raw_blocker_sq
        };
        *cursor = BareBlockerCursor {
            scanned_from: inner_start,
            scanned_until: limit,
            line_end,
            next_blocker: blocker,
            found_blocker,
            max_skipped_end,
            skipped_spans,
        };
        (blocker, crossed_limit, covered)
    }

    fn next_blocker(
        &mut self,
        s: &str,
        inner_start: usize,
        q: u8,
        mode: ScanMode,
        depth: usize,
        stop_at: usize,
    ) -> usize {
        let allow_newlines = mode != ScanMode::TopLevel;
        let (cached_hit, prev_line_end) = {
            let cursor = if q == b'"' {
                &self.blocker_dq
            } else {
                &self.blocker_sq
            };
            let hit = if cursor.line_end > 0
                && inner_start >= cursor.scanned_from
                && inner_start < cursor.line_end
                && if cursor.found_blocker {
                    inner_start <= cursor.next_blocker
                } else {
                    inner_start < cursor.scanned_until && stop_at <= cursor.scanned_until
                }
                && !is_strictly_inside_skipped_span(&cursor.skipped_spans, inner_start)
            {
                Some(cursor.next_blocker)
            } else {
                None
            };
            (hit, cursor.line_end)
        };
        if let Some(hit) = cached_hit {
            return hit;
        }

        let line_end = if prev_line_end > 0 && inner_start < prev_line_end {
            prev_line_end
        } else if allow_newlines {
            s.len()
        } else {
            s[inner_start..]
                .find(['\n', '\r'])
                .map_or(s.len(), |r| inner_start + r)
        };
        let limit = stop_at.min(line_end);
        let raw_slice = &s[inner_start..limit];

        let (blocker, found_blocker, skipped_spans, hit_memo) = if !raw_slice.contains('\\')
            || depth >= MAX_REDACTION_DEPTH
        {
            let (b, fb, ss, _) = self.next_blocker_raw(s, inner_start, q, mode, depth, limit, None);
            (b, fb, ss, false)
        } else {
            let sub_mode = if q == b'"' {
                ScanMode::InsideJsonString
            } else {
                ScanMode::InsideSingleQuotedString
            };
            let can_use_line_cache =
                limit == line_end || s.as_bytes().get(limit - 1) != Some(&b'\\');
            let unesc_slot = if q == b'"' {
                &mut self.unesc_dq
            } else {
                &mut self.unesc_sq
            };
            let reuse = can_use_line_cache
                && unesc_slot.as_ref().is_some_and(|(bs, le, _, _)| {
                    *le == line_end
                        && inner_start >= *bs
                        && (inner_start == *bs
                            || matches!(s.as_bytes().get(inner_start - 1), Some(b'"' | b'\'')))
                });
            let (base_start, u_start, owned_tmp);
            let (unesc, span_map): (&str, &SpanMap) = if can_use_line_cache {
                if !reuse {
                    let raw_line = &s[inner_start..line_end];
                    let (u, sm) = if q == b'"' {
                        unescape_json_with_spans(raw_line)
                    } else {
                        unescape_single_with_spans(raw_line)
                    };
                    *unesc_slot = Some((inner_start, line_end, u.into_owned(), sm));
                }
                let (bs, _, ref u, ref sm) = *unesc_slot.as_ref().unwrap();
                base_start = bs;
                u_start = if inner_start == bs {
                    0
                } else {
                    map_raw_to_unesc(sm, inner_start - bs)
                };
                let u_limit = if limit == line_end {
                    u.len()
                } else {
                    map_raw_to_unesc(sm, limit - bs)
                };
                let memo_slot = if q == b'"' {
                    &mut self.unesc_memo_dq
                } else {
                    &mut self.unesc_memo_sq
                };
                if memo_slot.base_start != base_start
                    || memo_slot.line_end != line_end
                    || memo_slot.memo.len() != u.len() + 1
                {
                    memo_slot.base_start = base_start;
                    memo_slot.line_end = line_end;
                    memo_slot.raw_limit = limit;
                    memo_slot.epoch = 1;
                    memo_slot.memo.clear();
                    memo_slot.memo.resize(u.len() + 1, (0, 0));
                    memo_slot.prev_case_c = None;
                    memo_slot.unesc_cache = None;
                } else if memo_slot.raw_limit != limit {
                    memo_slot.raw_limit = limit;
                    memo_slot.prev_case_c = None;
                    memo_slot.unesc_cache = None;
                    if memo_slot.epoch == u32::MAX {
                        memo_slot.epoch = 1;
                        memo_slot.memo.fill((0, 0));
                    } else {
                        memo_slot.epoch += 1;
                    }
                }
                (&u[..u_limit], sm)
            } else {
                base_start = inner_start;
                u_start = 0;
                owned_tmp = if q == b'"' {
                    unescape_json_with_spans(raw_slice)
                } else {
                    unescape_single_with_spans(raw_slice)
                };
                (owned_tmp.0.as_ref(), &owned_tmp.1)
            };
            let memo_slot = if q == b'"' {
                &mut self.unesc_memo_dq
            } else {
                &mut self.unesc_memo_sq
            };
            let mut fallback_cache;
            let unesc_cache: &mut BareLineCache = if can_use_line_cache {
                memo_slot.unesc_cache.get_or_insert_with(Default::default)
            } else {
                fallback_cache = BareLineCache::default();
                &mut fallback_cache
            };
            let mut skipped_spans = Vec::new();
            let mut just_redacted_at: Option<usize> = None;
            let mut u_pos = u_start;
            let mut backslashes = 0usize;
            let mut blocker = limit + 1;
            let mut found_blocker = false;
            let mut hit_memo = false;
            let mut path: Vec<usize> = Vec::new();
            let u_bytes = unesc.as_bytes();

            while u_pos < unesc.len() {
                let b = u_bytes[u_pos];
                let ch = unesc[u_pos..].chars().next().unwrap();
                let clean_state =
                    backslashes == 0 && !(ch == '\'' && just_redacted_at == Some(u_pos));
                if can_use_line_cache && clean_state {
                    let (ep, cached_b) = memo_slot.memo[u_pos];
                    if ep == memo_slot.epoch {
                        blocker = cached_b;
                        found_blocker = cached_b <= limit;
                        hit_memo = true;
                        break;
                    }
                    path.push(u_pos);
                }

                if ch == '{'
                    || (ch == '"' && backslashes.is_multiple_of(2))
                    || (ch == '\''
                        && (backslashes.is_multiple_of(2)
                            || (sub_mode == ScanMode::InsideSingleQuotedString && {
                                let (rs, re) = span_map.map_range(u_pos, u_pos + 1);
                                re - rs == 1
                            }))
                        && is_single_quote_opener(unesc, u_pos, just_redacted_at == Some(u_pos)))
                {
                    if ch == '"' && unesc[u_pos..].starts_with("\"[REDACTED]\"") && {
                        let (r1s, r1e) = span_map.map_range(u_pos, u_pos + 1);
                        let (r2s, r2e) = span_map.map_range(u_pos + 11, u_pos + 12);
                        r1e - r1s > 2 && r2e - r2s > 2
                    } {
                        just_redacted_at = None;
                        u_pos += 12;
                        backslashes = 0;
                        continue;
                    }
                    let (r_pos, _) = span_map.map_range(u_pos, u_pos);
                    blocker = base_start + r_pos;
                    found_blocker = true;
                    break;
                }

                if b == b'\\'
                    && backslashes.is_multiple_of(2)
                    && is_skipped_unicode_escape(u_bytes, u_pos, unesc.len(), sub_mode)
                {
                    u_pos += 6;
                    backslashes = 0;
                    continue;
                }

                if b == b'\\'
                    && backslashes.is_multiple_of(2)
                    && depth + 1 < MAX_REDACTION_DEPTH
                    && let Some(&q_in) = u_bytes.get(u_pos + 1)
                    && matches!(q_in, b'"' | b'\'')
                {
                    let inner_u = u_pos + 2;
                    if let Some((inner_end_u, _)) =
                        unesc_cache.next_strict_closer(unesc, inner_u, q_in, true)
                        && find_colon_after_key(
                            unesc,
                            inner_end_u + 2,
                            &unesc[inner_u..inner_end_u],
                            q_in,
                        )
                        .is_none()
                    {
                        let (raw_b, crossed, _) = unesc_cache.next_raw_blocker_info(
                            unesc,
                            inner_u,
                            q_in,
                            sub_mode,
                            depth + 1,
                            inner_end_u,
                            inner_end_u,
                        );
                        if !crossed
                            && inner_end_u < raw_b
                            && find_inline_secret_prefix_before_open_quote(
                                unesc,
                                inner_u,
                                inner_end_u,
                            )
                            .is_none()
                        {
                            if unesc[inner_u..inner_end_u].contains('\\') {
                                let (rs, re) = span_map.map_range(u_pos, inner_end_u + 2);
                                let abs = base_start + rs;
                                let clamped_end = (base_start + re).min(limit);
                                if clamped_end > abs {
                                    skipped_spans.push((abs, clamped_end));
                                }
                            }
                            just_redacted_at = None;
                            u_pos = inner_end_u + 2;
                            backslashes = 0;
                            continue;
                        }
                    }
                }

                if b == b'v'
                    && let Some(v_end) = match_v1_envelope_end_impl(unesc, u_pos, sub_mode, false)
                {
                    let (rs, re) = span_map.map_range(u_pos, v_end);
                    let abs = base_start + rs;
                    let clamped_end = (base_start + re).min(limit);
                    if clamped_end > abs {
                        skipped_spans.push((abs, clamped_end));
                    }
                    just_redacted_at = Some(v_end);
                    u_pos = v_end.max(u_pos + 1);
                    backslashes = 0;
                    continue;
                }

                if let Some((tok_start, quoted_kv_delims)) =
                    match_inline_secret_value_start(unesc, u_pos, true)
                {
                    if tok_start < unesc.len() {
                        let tb = u_bytes[tok_start];
                        if (tb == b'"'
                            || (tb == b'\'' && is_single_quote_opener(unesc, tok_start, false)))
                            && {
                                let (r_pos, r_end) = span_map.map_range(tok_start, tok_start + 1);
                                r_end - r_pos <= 2
                            }
                        {
                            let (r_pos, _) = span_map.map_range(tok_start, tok_start);
                            blocker = base_start + r_pos;
                            found_blocker = true;
                            break;
                        }
                        let bs_u = u_bytes[tok_start..]
                            .iter()
                            .take_while(|&&b| b == b'\\')
                            .count();
                        if tok_start + bs_u < unesc.len()
                            && matches!(u_bytes.get(tok_start + bs_u), Some(b'"' | b'\''))
                            && ((bs_u >= 2 && bs_u.is_multiple_of(2))
                                || (sub_mode == ScanMode::InsideSingleQuotedString
                                    && u_bytes[tok_start + bs_u] == b'\''))
                        {
                            let (r_pos, r_end) =
                                span_map.map_range(tok_start + bs_u, tok_start + bs_u + 1);
                            if (sub_mode == ScanMode::InsideSingleQuotedString
                                && u_bytes[tok_start + bs_u] == b'\''
                                && r_end - r_pos == 1)
                                || (bs_u >= 2 && bs_u.is_multiple_of(2) && r_end - r_pos <= 2)
                            {
                                blocker = base_start + r_pos;
                                found_blocker = true;
                                break;
                            }
                        }
                    }
                    let (is_case_a_or_b, is_case_b_same_q, case_b_inner) =
                        if tok_start < unesc.len() {
                            let bs = u_bytes[tok_start..]
                                .iter()
                                .take_while(|&&b| b == b'\\')
                                .count();
                            let is_case_b = !bs.is_multiple_of(2)
                                && matches!(u_bytes.get(tok_start + bs), Some(b'"' | b'\''));
                            let is_case_a = matches!(u_bytes[tok_start], b'"' | b'\'');
                            (
                                is_case_b || is_case_a,
                                is_case_b && u_bytes.get(tok_start + bs) == Some(&q),
                                tok_start + bs + 1,
                            )
                        } else {
                            (false, false, tok_start)
                        };
                    let (next_u, will_end_with_redacted) = if is_case_a_or_b {
                        let (nu, wer, _) = redact_token_at_span(
                            unesc,
                            tok_start,
                            sub_mode,
                            quoted_kv_delims,
                            depth + 1,
                            None,
                            None,
                            unesc_cache,
                            None,
                        );
                        if wer
                            && is_case_b_same_q
                            && nu == unesc.len()
                            && unesc.get(case_b_inner..) != Some("[REDACTED]")
                        {
                            let (r_pos, _) = span_map.map_range(tok_start, tok_start);
                            blocker = base_start + r_pos;
                            found_blocker = true;
                            break;
                        }
                        (nu, wer)
                    } else if tok_start < unesc.len() {
                        let raw_top_sm = (mode == ScanMode::TopLevel).then_some(span_map);
                        let tok_end = if can_use_line_cache {
                            find_unquoted_token_end_memoized(
                                unesc,
                                tok_start,
                                sub_mode,
                                raw_top_sm,
                                &mut memo_slot.prev_case_c,
                            )
                        } else {
                            find_unquoted_token_end_until(unesc, tok_start, unesc.len(), sub_mode)
                        };
                        match chain_case_c_quote_end_in_unesc(
                            unesc,
                            span_map,
                            tok_start,
                            tok_end,
                            sub_mode,
                            depth + 1,
                            unesc_cache,
                        ) {
                            Ok((nu, wer)) => (nu, wer),
                            Err(r_pos) => {
                                blocker = base_start + r_pos;
                                found_blocker = true;
                                break;
                            }
                        }
                    } else {
                        (unesc.len(), false)
                    };
                    let (rs, re) = span_map.map_range(u_pos, next_u);
                    let abs = base_start + rs;
                    let clamped_end = (base_start + re).min(limit);
                    if clamped_end > abs {
                        skipped_spans.push((abs, clamped_end));
                    }
                    just_redacted_at = will_end_with_redacted.then_some(next_u);
                    u_pos = next_u.max(u_pos + 1);
                    backslashes = 0;
                    continue;
                }

                if b.is_ascii_alphanumeric() || b == b'_' {
                    u_pos += 1;
                    while u_pos < unesc.len()
                        && (u_bytes[u_pos].is_ascii_alphanumeric() || u_bytes[u_pos] == b'_')
                    {
                        u_pos += 1;
                    }
                    backslashes = 0;
                } else {
                    if ch == '\\' {
                        backslashes += 1;
                    } else {
                        backslashes = 0;
                    }
                    u_pos += ch.len_utf8();
                }
            }

            if can_use_line_cache {
                let mark = (memo_slot.epoch, blocker);
                for u in path {
                    memo_slot.memo[u] = mark;
                }
            }

            (blocker, found_blocker, skipped_spans, hit_memo)
        };

        if hit_memo {
            return blocker;
        }

        let cursor = if q == b'"' {
            &mut self.blocker_dq
        } else {
            &mut self.blocker_sq
        };
        *cursor = BareBlockerCursor {
            scanned_from: inner_start,
            scanned_until: limit,
            line_end,
            next_blocker: blocker,
            found_blocker,
            max_skipped_end: 0,
            skipped_spans,
        };
        blocker
    }
}

fn prev_non_json_ws_char(s: &str, pos: usize) -> Option<char> {
    s[..pos]
        .trim_end_matches([' ', '\t', '\n', '\r'])
        .chars()
        .next_back()
}

fn contains_unredacted_v1(s: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(rel) = s[search_from..].find("v1.") {
        let abs = search_from + rel;
        if match_v1_envelope_end_impl(s, abs, ScanMode::TopLevel, false).is_some() {
            return true;
        }
        search_from = abs + 3;
    }
    false
}

fn is_bare_key_colon_inner(
    s: &str,
    bs_pos: usize,
    q: u8,
    line_end: usize,
    stop_on_newline: bool,
) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.get(bs_pos) != Some(&b'\\') || bytes.get(bs_pos + 1) != Some(&q) {
        return None;
    }
    let key_start = bs_pos + 2;
    let mut key_end = None;
    let mut i = key_start;
    while i + 1 < line_end {
        if stop_on_newline && (bytes[i] == b'\n' || bytes[i] == b'\r') {
            return None;
        }
        if bytes[i] == b'\\' && bytes[i + 1] == q {
            let preceded_by_bs = i > key_start && bytes[i - 1] == b'\\';
            if !preceded_by_bs {
                key_end = Some(i);
                break;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    let key_end = key_end?;
    if key_end <= key_start {
        return None;
    }
    let horiz_colon = skip_horiz_ws(s, key_end + 2);
    let has_colon = if bytes.get(horiz_colon) == Some(&b':') {
        true
    } else {
        let json_colon = skip_json_ws(s, key_end + 2);
        bytes.get(json_colon) == Some(&b':')
    };
    if !has_colon {
        return None;
    }
    let (key_unesc, _) = if q == b'"' {
        unescape_json_with_spans(&s[key_start..key_end])
    } else {
        unescape_single_with_spans(&s[key_start..key_end])
    };
    if !key_unesc.is_empty()
        && key_unesc != "[REDACTED]"
        && !key_unesc.contains("v1.[REDACTED]")
        && !contains_unredacted_v1(&key_unesc)
        && (!key_unesc.chars().any(char::is_whitespace)
            || prev_non_json_ws_char(s, bs_pos) == Some('{'))
    {
        Some(key_unesc.into_owned())
    } else {
        None
    }
}

fn is_bare_key_colon_at(
    s: &str,
    bs_pos: usize,
    q: u8,
    line_end: usize,
    stop_on_newline: bool,
) -> bool {
    is_bare_key_colon_inner(s, bs_pos, q, line_end, stop_on_newline).is_some()
}

fn is_bare_sensitive_key_colon_at(s: &str, bs_pos: usize, q: u8) -> bool {
    is_bare_key_colon_inner(s, bs_pos, q, s.len(), true).is_some_and(|k| is_sensitive_field(&k))
}

fn starts_with_bare_escaped_key_colon(s: &str, bs_pos: usize) -> bool {
    let bytes = s.as_bytes();
    if bytes.get(bs_pos) != Some(&b'\\') {
        return false;
    }
    let Some(&q) = bytes.get(bs_pos + 1) else {
        return false;
    };
    if !matches!(q, b'"' | b'\'') {
        return false;
    }
    is_bare_key_colon_at(s, bs_pos, q, s.len(), true)
}

fn quoted_key_colon_inner(s: &str, quote_pos: usize, q: u8) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.get(quote_pos) != Some(&q) {
        return None;
    }
    let key_start = quote_pos + 1;
    let key_end = find_closed_quote_end(s, key_start, q, false)?;
    if key_end <= key_start {
        return None;
    }
    let horiz_colon = skip_horiz_ws(s, key_end + 1);
    let has_colon = if bytes.get(horiz_colon) == Some(&b':') {
        true
    } else {
        let json_colon = skip_json_ws(s, key_end + 1);
        bytes.get(json_colon) == Some(&b':')
    };
    if !has_colon {
        return None;
    }
    let (key_unesc, _) = if q == b'"' {
        unescape_json_with_spans(&s[key_start..key_end])
    } else {
        unescape_single_with_spans(&s[key_start..key_end])
    };
    if !key_unesc.is_empty()
        && key_unesc != "[REDACTED]"
        && !key_unesc.contains("v1.[REDACTED]")
        && !contains_unredacted_v1(&key_unesc)
        && (!key_unesc.chars().any(char::is_whitespace)
            || prev_non_json_ws_char(s, quote_pos) == Some('{'))
    {
        Some(key_unesc.into_owned())
    } else {
        None
    }
}

fn starts_with_quoted_key_colon(s: &str, quote_pos: usize, q: u8) -> bool {
    quoted_key_colon_inner(s, quote_pos, q).is_some()
}

fn starts_with_sensitive_quoted_key_colon(s: &str, quote_pos: usize, q: u8) -> bool {
    quoted_key_colon_inner(s, quote_pos, q).is_some_and(|k| is_sensitive_field(&k))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineQuotePrefix {
    SplitAt(usize),
    BearerAfterApiKey(usize),
}

fn is_quote_or_bare_escaped_quote_at(s: &str, idx: usize) -> bool {
    let bytes = s.as_bytes();
    if matches!(bytes.get(idx), Some(b'"' | b'\'')) {
        return true;
    }
    let bs = bytes[idx..].iter().take_while(|&&b| b == b'\\').count();
    !bs.is_multiple_of(2) && matches!(bytes.get(idx + bs), Some(b'"' | b'\''))
}

fn skip_inline_val_ws(s: &str, idx: usize, allow_newlines: bool) -> usize {
    let horiz = skip_horiz_ws(s, idx);
    if !allow_newlines {
        return horiz;
    }
    let json_ws = skip_json_ws(s, idx);
    if json_ws > horiz && is_quote_or_bare_escaped_quote_at(s, json_ws) {
        json_ws
    } else {
        horiz
    }
}

fn is_inside_v1_envelope_at(s: &str, inner_start: usize, abs_start: usize) -> bool {
    let bytes = s.as_bytes();
    if abs_start <= inner_start || bytes[abs_start - 1] != b'.' {
        return false;
    }
    let mut cur = abs_start - 1;
    for _ in 0..2 {
        let seg_end = cur;
        while cur > inner_start && is_b64url_byte(bytes[cur - 1]) {
            cur -= 1;
        }
        if cur == seg_end || cur <= inner_start || bytes[cur - 1] != b'.' {
            return false;
        }
        cur -= 1;
    }
    if cur < inner_start + 2 || &bytes[cur - 2..cur + 1] != b"v1." {
        return false;
    }
    let v1_pos = cur - 2;
    match_v1_envelope_end_impl(s, v1_pos, ScanMode::TopLevel, false)
        .is_some_and(|v_end| v_end > abs_start)
}

fn find_inline_secret_prefix_before_open_quote(
    s: &str,
    inner_start: usize,
    open_quote_pos: usize,
) -> Option<InlineQuotePrefix> {
    let bytes = s.as_bytes();
    let open_bs = bytes[open_quote_pos..]
        .iter()
        .take_while(|&&b| b == b'\\')
        .count();
    let (open_q, after_pos) = if !open_bs.is_multiple_of(2) {
        (
            bytes.get(open_quote_pos + open_bs).copied(),
            open_quote_pos + open_bs + 1,
        )
    } else {
        (bytes.get(open_quote_pos).copied(), open_quote_pos + 1)
    };
    let next_ok = open_q.is_some_and(|oq| {
        let qchar = char::from(oq);
        s.get(after_pos..)
            .and_then(|t| t.chars().next())
            .is_some_and(|c| {
                !c.is_whitespace() && !matches!(c, ',' | '}' | ']' | ')' | ';') && c != qchar
            })
    });
    if !next_ok || open_quote_pos <= inner_start {
        return None;
    }
    let span = &s[inner_start..open_quote_pos];
    let trimmed = span.trim_end_matches([' ', '\t', '\r', '\n']);
    if trimmed.is_empty() {
        return None;
    }
    let had_ws = trimmed.len() < span.len();
    let trimmed_abs_end = inner_start + trimmed.len();

    let check_boundary = |abs_start: usize| -> bool {
        prev_boundary_char(s, abs_start)
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    };
    let check_auth_colon_boundary = |abs_start: usize| -> bool {
        prev_boundary_char(s, abs_start).is_none_or(|c| !c.is_alphanumeric() && c != '_')
    };

    let match_auth_prefix_before_scheme = |scheme_abs_start: usize| -> (Option<usize>, bool) {
        let mut cur_end = scheme_abs_start;
        let mut outermost_auth: Option<usize> = None;
        let mut outermost_sensitive: Option<usize> = None;
        let mut saw_auth_root = false;
        loop {
            let before = &s[inner_start..cur_end];
            // (abs, is_auth, is_sensitive_root)
            let mut found: Option<(usize, bool, bool)> = None;
            for field in SENSITIVE_FIELDS {
                if before.len() > field.len() && before.ends_with('=') {
                    let eq_abs = cur_end - (field.len() + 1);
                    if s.get(eq_abs..cur_end - 1)
                        .is_some_and(|sub| sub.eq_ignore_ascii_case(field))
                        && check_boundary(eq_abs)
                        && !is_inside_v1_envelope_at(s, inner_start, eq_abs)
                    {
                        let is_auth = field.eq_ignore_ascii_case("proxy-authorization")
                            || field.eq_ignore_ascii_case("x-authorization")
                            || field.eq_ignore_ascii_case("authorization");
                        found = Some((eq_abs, is_auth, true));
                        break;
                    }
                }
            }
            if found.is_none() {
                let before_ws = before.trim_end_matches([' ', '\t']);
                for hdr in [
                    "proxy-authorization:",
                    "x-authorization:",
                    "authorization:",
                    "x-api-key:",
                    "api-key:",
                ] {
                    if before_ws.len() >= hdr.len() {
                        let colon_abs = inner_start + before_ws.len() - hdr.len();
                        if s.get(colon_abs..inner_start + before_ws.len())
                            .is_some_and(|sub| sub.eq_ignore_ascii_case(hdr))
                            && if hdr == "authorization:" {
                                check_auth_colon_boundary(colon_abs)
                            } else {
                                check_boundary(colon_abs)
                            }
                            && !is_inside_v1_envelope_at(s, inner_start, colon_abs)
                        {
                            let is_auth = matches!(
                                hdr,
                                "proxy-authorization:" | "x-authorization:" | "authorization:"
                            );
                            found = Some((colon_abs, is_auth, true));
                            break;
                        }
                    }
                }
                if found.is_none() && before_ws.len() < before.len() {
                    for sch in ["bearer", "basic", "token"] {
                        if before_ws.len() >= sch.len() {
                            let sch_abs = inner_start + before_ws.len() - sch.len();
                            if s.get(sch_abs..inner_start + before_ws.len())
                                .is_some_and(|sub| sub.eq_ignore_ascii_case(sch))
                                && check_boundary(sch_abs)
                                && !is_inside_v1_envelope_at(s, inner_start, sch_abs)
                            {
                                found = Some((sch_abs, false, false));
                                break;
                            }
                        }
                    }
                }
            }
            match found {
                Some((abs, is_auth, is_sensitive_root)) => {
                    if saw_auth_root && !is_auth {
                        break;
                    }
                    if is_auth {
                        saw_auth_root = true;
                        outermost_auth = Some(abs);
                    } else if is_sensitive_root && !saw_auth_root {
                        outermost_sensitive = Some(abs);
                    } else if !is_sensitive_root && outermost_sensitive.is_some() {
                        break;
                    }
                    cur_end = abs;
                }
                None => break,
            }
        }
        if saw_auth_root {
            (outermost_auth, true)
        } else {
            (outermost_sensitive, false)
        }
    };

    if trimmed.ends_with(':') {
        for hdr in [
            "proxy-authorization:",
            "x-authorization:",
            "authorization:",
            "x-api-key:",
            "api-key:",
        ] {
            if trimmed.len() >= hdr.len() {
                let abs_start = trimmed_abs_end - hdr.len();
                if s.get(abs_start..trimmed_abs_end)
                    .is_some_and(|sub| sub.eq_ignore_ascii_case(hdr))
                    && if hdr == "authorization:" {
                        check_auth_colon_boundary(abs_start)
                    } else {
                        check_boundary(abs_start)
                    }
                    && !is_inside_v1_envelope_at(s, inner_start, abs_start)
                {
                    return Some(InlineQuotePrefix::SplitAt(abs_start));
                }
            }
        }
        return None;
    }

    if trimmed.ends_with('=') {
        let without_eq_end = trimmed_abs_end - 1;
        let without_eq_len = trimmed.len() - 1;
        for field in SENSITIVE_FIELDS {
            if without_eq_len >= field.len() {
                let abs_start = without_eq_end - field.len();
                if s.get(abs_start..without_eq_end)
                    .is_some_and(|sub| sub.eq_ignore_ascii_case(field))
                    && check_boundary(abs_start)
                    && !is_inside_v1_envelope_at(s, inner_start, abs_start)
                {
                    return Some(InlineQuotePrefix::SplitAt(abs_start));
                }
            }
        }
        return None;
    }

    if !had_ws {
        return None;
    }

    let mut scheme_end = trimmed_abs_end;
    let mut earliest_scheme_abs = None;
    let mut earliest_scheme_is_bearer = false;
    let mut last_scheme_abs = None;
    let mut last_scheme_is_bearer = false;
    let mut scheme_count = 0usize;
    loop {
        let cur_span = &s[inner_start..scheme_end];
        let cur_trimmed = if scheme_count == 0 {
            cur_span
        } else {
            let t = cur_span.trim_end_matches([' ', '\t']);
            if t.len() == cur_span.len() {
                break;
            }
            t
        };
        let cur_end = inner_start + cur_trimmed.len();
        let matched = ["bearer", "basic", "token"].iter().find(|&&sch| {
            cur_trimmed.len() >= sch.len()
                && s.get(cur_end - sch.len()..cur_end)
                    .is_some_and(|sub| sub.eq_ignore_ascii_case(sch))
                && check_boundary(cur_end - sch.len())
                && !is_inside_v1_envelope_at(s, inner_start, cur_end - sch.len())
        });
        let Some(&sch) = matched else {
            break;
        };
        let sch_abs = cur_end - sch.len();
        if scheme_count == 0 {
            last_scheme_is_bearer = sch == "bearer";
            last_scheme_abs = Some(sch_abs);
        }
        earliest_scheme_is_bearer = sch == "bearer";
        earliest_scheme_abs = Some(sch_abs);
        scheme_end = sch_abs;
        scheme_count += 1;
    }

    if let Some(earliest_abs) = earliest_scheme_abs {
        let (root_opt, saw_auth_root) = match_auth_prefix_before_scheme(earliest_abs);
        if saw_auth_root && let Some(auth_abs) = root_opt {
            return Some(InlineQuotePrefix::SplitAt(auth_abs));
        }
        if last_scheme_is_bearer && let Some(bearer_abs) = last_scheme_abs {
            let prev_b = prev_boundary_char(s, bearer_abs);
            let after_v1_eq = prev_b == Some('=')
                && bearer_abs >= inner_start + 2
                && bytes[bearer_abs - 1] == b'='
                && {
                    let mut seg3_start = bearer_abs - 1;
                    while seg3_start > inner_start && is_b64url_byte(bytes[seg3_start - 1]) {
                        seg3_start -= 1;
                    }
                    seg3_start < bearer_abs - 1
                        && is_inside_v1_envelope_at(s, inner_start, seg3_start)
                };
            if prev_b.is_some_and(|c| c == ':' || c == '=') && !after_v1_eq {
                return None;
            }
            if check_boundary(bearer_abs) {
                let before_ws = s[inner_start..bearer_abs].trim_end_matches([' ', '\t']);
                let before_ws_end = inner_start + before_ws.len();
                for hdr in ["x-api-key:", "api-key:"] {
                    if before_ws.len() >= hdr.len() {
                        let hdr_abs = before_ws_end - hdr.len();
                        if s.get(hdr_abs..before_ws_end)
                            .is_some_and(|sub| sub.eq_ignore_ascii_case(hdr))
                            && check_boundary(hdr_abs)
                            && !is_inside_v1_envelope_at(s, inner_start, hdr_abs)
                        {
                            return Some(InlineQuotePrefix::BearerAfterApiKey(bearer_abs));
                        }
                    }
                }
                if let Some(root_abs) = root_opt {
                    return Some(InlineQuotePrefix::SplitAt(root_abs));
                }
                return Some(InlineQuotePrefix::SplitAt(bearer_abs));
            }
        }
        if let Some(root_abs) = root_opt {
            return Some(InlineQuotePrefix::SplitAt(root_abs));
        }
        if earliest_scheme_is_bearer {
            return Some(InlineQuotePrefix::SplitAt(earliest_abs));
        }
    }

    None
}

fn case_c_chain_quote_pos(
    s: &str,
    tok_start: usize,
    tok_end: usize,
    allow_newlines: bool,
) -> usize {
    let tok = &s[tok_start..tok_end];
    if tok.ends_with(':')
        || tok.ends_with('=')
        || (tok.contains([':', '='])
            && [b"bearer".as_slice(), b"basic", b"token"]
                .iter()
                .any(|sch| {
                    tok.len() > sch.len()
                        && tok.as_bytes()[tok.len() - sch.len()..].eq_ignore_ascii_case(sch)
                }))
    {
        skip_inline_val_ws(s, tok_end, allow_newlines)
    } else {
        tok_end
    }
}

fn chain_case_c_quote_end_in_unesc(
    unesc: &str,
    span_map: &SpanMap,
    tok_start: usize,
    tok_end: usize,
    sub_mode: ScanMode,
    sub_depth: usize,
    unesc_cache: &mut BareLineCache,
) -> Result<(usize, bool), usize> {
    let u_bytes = unesc.as_bytes();
    if tok_end < unesc.len() {
        let quote_pos =
            case_c_chain_quote_pos(unesc, tok_start, tok_end, sub_mode != ScanMode::TopLevel);
        if quote_pos < unesc.len()
            && is_quote_or_bare_escaped_quote_at(unesc, quote_pos)
            && find_inline_secret_prefix_before_open_quote(unesc, tok_start, quote_pos).is_some()
        {
            if matches!(u_bytes.get(quote_pos), Some(b'"' | b'\'')) {
                if (u_bytes[quote_pos] == b'"' || is_single_quote_opener(unesc, quote_pos, false))
                    && {
                        let (r_pos, r_end) = span_map.map_range(quote_pos, quote_pos + 1);
                        r_end - r_pos <= 2
                    }
                {
                    let (r_pos, _) = span_map.map_range(quote_pos, quote_pos);
                    return Err(r_pos);
                }
                if unesc_cache
                    .find_closed_quote_cached(unesc, quote_pos + 1, u_bytes[quote_pos], true)
                    .is_none()
                {
                    let (r_pos, _) = span_map.map_range(quote_pos, quote_pos);
                    return Err(r_pos);
                }
                let (nu, wer, _) = redact_token_at_span(
                    unesc,
                    quote_pos,
                    sub_mode,
                    false,
                    sub_depth,
                    None,
                    None,
                    unesc_cache,
                    None,
                );
                if wer {
                    let (r_pos, _) = span_map.map_range(quote_pos, quote_pos);
                    return Err(r_pos);
                }
                return Ok((nu, wer));
            }
            let outer_q = match sub_mode {
                ScanMode::InsideJsonString => b'"',
                ScanMode::InsideSingleQuotedString => b'\'',
                ScanMode::TopLevel => 0,
            };
            let bs_q = u_bytes[quote_pos..]
                .iter()
                .take_while(|&&b| b == b'\\')
                .count();
            let is_case_b_same_q =
                !bs_q.is_multiple_of(2) && u_bytes.get(quote_pos + bs_q) == Some(&outer_q);
            let (nu, wer, _) = redact_token_at_span(
                unesc,
                quote_pos,
                sub_mode,
                false,
                sub_depth,
                None,
                None,
                unesc_cache,
                None,
            );
            if wer && is_case_b_same_q && nu == unesc.len() {
                let (r_pos, _) = span_map.map_range(quote_pos, quote_pos);
                return Err(r_pos);
            }
            return Ok((nu, wer));
        }
    }
    Ok((
        tok_end.max(next_char_boundary(unesc, tok_start)),
        tok_end > tok_start,
    ))
}

fn find_truncation_end_skipping_redacted_until<F>(
    s: &str,
    start: usize,
    limit: usize,
    is_stop: F,
) -> usize
where
    F: Fn(usize, char, usize) -> bool,
{
    let end = limit.min(s.len());
    let mut cursor = start;
    let mut backslashes = 0usize;
    while cursor < end {
        if s[cursor..end].starts_with("[REDACTED]") {
            cursor += "[REDACTED]".len();
            backslashes = 0;
            continue;
        }
        let ch = s[cursor..].chars().next().unwrap();
        if is_stop(cursor, ch, backslashes) {
            return cursor;
        }
        if ch == '\\' {
            backslashes += 1;
        } else {
            backslashes = 0;
        }
        cursor += ch.len_utf8();
    }
    end
}

fn find_bare_truncation_end_until(
    s: &str,
    start: usize,
    limit: usize,
    qchar: char,
    quoted_kv_delims: bool,
) -> usize {
    let end = limit.min(s.len());
    let mut cursor = start;
    let mut backslashes = 0usize;
    while cursor < end {
        if s[cursor..end].starts_with("[REDACTED]") {
            cursor += "[REDACTED]".len();
            backslashes = 0;
            continue;
        }
        let ch = s[cursor..].chars().next().unwrap();
        if ch == '\\' {
            backslashes += 1;
            cursor += 1;
            continue;
        }
        if matches!(ch, '\n' | '\r' | '}') || (quoted_kv_delims && matches!(ch, ',' | ';' | '&')) {
            return cursor;
        }
        if ch == qchar && backslashes.is_multiple_of(2) {
            return cursor;
        }
        backslashes = 0;
        cursor += ch.len_utf8();
    }
    end
}

fn is_pre_redacted_v1_at(s: &str, pos: usize) -> bool {
    let red_prefix = "v1.[REDACTED]";
    if !s[pos..].starts_with(red_prefix) {
        return false;
    }
    if prev_boundary_char(s, pos).is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return false;
    }
    let after = pos + red_prefix.len();
    let bytes = s.as_bytes();
    !(bytes.get(after) == Some(&b'.')
        && (bytes.get(after + 1).is_some_and(|&b| is_b64url_byte(b))
            || s[after + 1..].starts_with("[REDACTED]")))
}

fn starts_with_inline_secret_trigger(s: &str, pos: usize, mode: ScanMode) -> bool {
    if pos >= s.len() {
        return false;
    }
    if match_inline_secret_value_start(s, pos, mode != ScanMode::TopLevel).is_some() {
        return true;
    }
    if prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
        && (s
            .get(pos..pos + 20)
            .is_some_and(|t| t.eq_ignore_ascii_case("proxy-authorization:"))
            || s.get(pos..pos + 16)
                .is_some_and(|t| t.eq_ignore_ascii_case("x-authorization:")))
    {
        return true;
    }
    (s.as_bytes()[pos] == b'v' && match_v1_envelope_end_impl(s, pos, mode, false).is_some())
        || is_pre_redacted_v1_at(s, pos)
}

fn should_stop_case_c_quote(
    s: &str,
    quote_pos: usize,
    backslashes: usize,
    mode: ScanMode,
    checked_quote_run_until: &mut usize,
) -> Option<usize> {
    let bytes = s.as_bytes();
    let q = *bytes.get(quote_pos)?;
    if !matches!(q, b'"' | b'\'') {
        return None;
    }
    let stop_pos = if !backslashes.is_multiple_of(2) {
        quote_pos - backslashes
    } else {
        quote_pos
    };
    if s[quote_pos + 1..].starts_with("[REDACTED]") {
        return Some(stop_pos);
    }
    if backslashes.is_multiple_of(2) && starts_with_quoted_key_colon(s, quote_pos, q) {
        return Some(stop_pos);
    }
    if backslashes == 1 && starts_with_bare_escaped_key_colon(s, quote_pos - 1) {
        return Some(stop_pos);
    }
    if quote_pos >= *checked_quote_run_until {
        let mut probe = quote_pos + 1;
        while probe < bytes.len() && matches!(bytes[probe], b'"' | b'\'' | b'\\') {
            probe += 1;
        }
        *checked_quote_run_until = probe;
        if probe < bytes.len() {
            let inline_non_empty =
                match_inline_secret_value_start(s, probe, mode != ScanMode::TopLevel).is_some_and(
                    |(tok_start, _)| {
                        s.get(tok_start..)
                            .and_then(|t| t.chars().next())
                            .is_some_and(|c| {
                                !c.is_whitespace()
                                    && !matches!(c, ',' | ';' | '&' | '}' | ']' | ')')
                            })
                    },
                ) || (prev_boundary_char(s, probe)
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
                    && (s
                        .get(probe..probe + 20)
                        .is_some_and(|t| t.eq_ignore_ascii_case("proxy-authorization:"))
                        || s.get(probe..probe + 16)
                            .is_some_and(|t| t.eq_ignore_ascii_case("x-authorization:"))));
            if bytes[probe] == b'{'
                || inline_non_empty
                || (bytes[probe] == b'v'
                    && match_v1_envelope_end_impl(s, probe, mode, false).is_some())
                || is_pre_redacted_v1_at(s, probe)
                || s[probe..].starts_with("[REDACTED]")
            {
                return Some(stop_pos);
            }
        }
    }
    None
}

fn find_unquoted_token_end_until(s: &str, start: usize, limit: usize, mode: ScanMode) -> usize {
    let end = limit.min(s.len());
    let mut cursor = start;
    let mut backslashes = 0usize;
    let mut checked_quote_run_until = 0usize;
    while cursor < end {
        if s[cursor..end].starts_with("[REDACTED]") {
            let at_start = cursor == start;
            cursor += "[REDACTED]".len();
            backslashes = 0;
            if at_start && {
                let raw_opp_quote = (mode == ScanMode::InsideJsonString
                    && s[cursor..].starts_with('\''))
                    || (mode == ScanMode::InsideSingleQuotedString && s[cursor..].starts_with('"'));
                let rest = s[cursor..].trim_start_matches('\\');
                let bs = s[cursor..].len() - rest.len();
                rest.is_empty()
                    || (rest.starts_with(['"', '\''])
                        && (mode == ScanMode::TopLevel
                            || raw_opp_quote
                            || bs == 0
                            || rest[1..].chars().next().is_none_or(|c| {
                                c.is_whitespace()
                                    || matches!(c, ',' | ';' | '&' | '}' | ']' | ':' | '"' | '\'')
                            })
                            || should_stop_case_c_quote(s, cursor + bs, bs, mode, &mut 0)
                                .is_some()))
            } {
                return cursor;
            }
            if cursor < end && starts_with_inline_secret_trigger(s, cursor, mode) {
                return cursor;
            }
            continue;
        }
        let ch = s[cursor..].chars().next().unwrap();
        if ch == '\\' {
            backslashes += 1;
            cursor += 1;
            continue;
        }
        if mode == ScanMode::TopLevel && (ch == '"' || ch == '\'') {
            if backslashes.is_multiple_of(2) {
                return cursor;
            }
            let after_q = cursor + 1;
            let stop_bare_q = after_q >= end
                || s[after_q..end].chars().next().is_none_or(|c| {
                    c.is_whitespace() || matches!(c, ',' | ';' | '&' | '}' | ']' | '"' | '\'')
                });
            if stop_bare_q {
                return cursor - backslashes;
            }
            if let Some(stop) =
                should_stop_case_c_quote(s, cursor, backslashes, mode, &mut checked_quote_run_until)
            {
                return stop;
            }
            backslashes = 0;
            cursor += 1;
            continue;
        }
        if mode != ScanMode::TopLevel
            && (ch == '"' || ch == '\'')
            && let Some(stop) =
                should_stop_case_c_quote(s, cursor, backslashes, mode, &mut checked_quote_run_until)
        {
            return stop;
        }
        if ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | '}' | ']') {
            return cursor;
        }
        backslashes = 0;
        cursor += ch.len_utf8();
    }
    end
}

fn find_unquoted_token_end(s: &str, start: usize, mode: ScanMode) -> usize {
    find_unquoted_token_end_until(s, start, s.len(), mode)
}

fn skip_horiz_ws(s: &str, mut idx: usize) -> usize {
    let bytes = s.as_bytes();
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    idx
}

fn skip_json_ws(s: &str, mut idx: usize) -> usize {
    let bytes = s.as_bytes();
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t' | b'\n' | b'\r') {
        idx += 1;
    }
    idx
}

fn count_trailing_bs(bytes: &[u8]) -> usize {
    bytes.iter().rev().take_while(|&&b| b == b'\\').count()
}

fn emit_edit_if_changed(s: &str, start: usize, end: usize, rep: &str, edits: &mut Vec<TextEdit>) {
    if end > start && &s[start..end] != rep {
        edits.push(TextEdit {
            start,
            end,
            replacement: rep.to_string(),
            preserve_trailing_sq_escape: false,
            paired_dq_open: None,
            from_unclosed_quote: false,
        });
    }
}

fn emit_paired_quote_edit(
    s: &str,
    inner_start: usize,
    end: usize,
    q: u8,
    edits: &mut Vec<TextEdit>,
) {
    if end > inner_start && &s[inner_start..end] != "[REDACTED]" {
        edits.push(TextEdit {
            start: inner_start,
            end,
            replacement: "[REDACTED]".to_string(),
            preserve_trailing_sq_escape: false,
            paired_dq_open: (q == b'"').then(|| inner_start - 1),
            from_unclosed_quote: false,
        });
    }
}

fn emit_edit_preserving_sq_escape(
    s: &str,
    start: usize,
    end: usize,
    rep: &str,
    edits: &mut Vec<TextEdit>,
) {
    if end > start && &s[start..end] != rep {
        edits.push(TextEdit {
            start,
            end,
            replacement: rep.to_string(),
            preserve_trailing_sq_escape: true,
            paired_dq_open: None,
            from_unclosed_quote: false,
        });
    }
}

fn mark_last_edit_unclosed(edits: &mut [TextEdit], prev_len: usize) {
    for e in &mut edits[prev_len..] {
        e.from_unclosed_quote = true;
    }
}

fn ends_with_inline_secret_prefix_on_line(
    s: &str,
    line_start: usize,
    end: usize,
    allow_ws_after_eq: bool,
) -> bool {
    if end <= line_start {
        return false;
    }
    let sub = &s[line_start..end];
    let sub_trimmed = sub.trim_end_matches([' ', '\t']);
    if sub_trimmed.is_empty() {
        return false;
    }
    let had_trailing_ws = sub_trimmed.len() < sub.len();
    let trimmed_abs_end = line_start + sub_trimmed.len();

    let check_boundary = |abs_start: usize| -> bool {
        prev_boundary_char(s, abs_start)
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    };
    let check_auth_colon_boundary = |abs_start: usize| -> bool {
        prev_boundary_char(s, abs_start).is_none_or(|c| !c.is_alphanumeric() && c != '_')
    };

    let matches_hdr_at_end = |cur_end: usize| -> Option<(usize, bool)> {
        let cur_slice = &s[line_start..cur_end];
        for hdr in [
            "proxy-authorization:",
            "x-authorization:",
            "authorization:",
            "x-api-key:",
            "api-key:",
        ] {
            if cur_slice.len() >= hdr.len() {
                let abs_start = cur_end - hdr.len();
                if s.get(abs_start..cur_end)
                    .is_some_and(|t| t.eq_ignore_ascii_case(hdr))
                    && if hdr == "authorization:" {
                        check_auth_colon_boundary(abs_start)
                    } else {
                        check_boundary(abs_start)
                    }
                {
                    let is_auth = matches!(
                        hdr,
                        "proxy-authorization:" | "x-authorization:" | "authorization:"
                    );
                    return Some((abs_start, is_auth));
                }
            }
        }
        None
    };

    let matches_eq_at_end = |cur_end: usize| -> Option<(usize, bool)> {
        let cur_slice = &s[line_start..cur_end];
        if !cur_slice.ends_with('=') {
            return None;
        }
        let without_eq_end = cur_end - 1;
        let without_eq_len = cur_slice.len() - 1;
        for field in SENSITIVE_FIELDS {
            if without_eq_len >= field.len() {
                let abs_start = without_eq_end - field.len();
                if s.get(abs_start..without_eq_end)
                    .is_some_and(|t| t.eq_ignore_ascii_case(field))
                    && check_boundary(abs_start)
                {
                    let is_auth = field.eq_ignore_ascii_case("proxy-authorization")
                        || field.eq_ignore_ascii_case("x-authorization")
                        || field.eq_ignore_ascii_case("authorization");
                    return Some((abs_start, is_auth));
                }
            }
        }
        None
    };

    if sub_trimmed.ends_with(':') {
        return matches_hdr_at_end(trimmed_abs_end).is_some();
    }
    if sub_trimmed.ends_with('=') {
        return (allow_ws_after_eq || !had_trailing_ws)
            && matches_eq_at_end(trimmed_abs_end).is_some();
    }
    if !had_trailing_ws {
        return false;
    }

    let mut scheme_end = trimmed_abs_end;
    let mut earliest_scheme_abs = None;
    let mut earliest_scheme_is_bearer = false;
    let mut scheme_count = 0usize;
    loop {
        let cur_span = &s[line_start..scheme_end];
        let cur_trimmed = if scheme_count == 0 {
            cur_span
        } else {
            let t = cur_span.trim_end_matches([' ', '\t']);
            if t.len() == cur_span.len() {
                break;
            }
            t
        };
        let cur_end = line_start + cur_trimmed.len();
        let matched = ["bearer", "basic", "token"].iter().find(|&&sch| {
            cur_trimmed.len() >= sch.len()
                && s.get(cur_end - sch.len()..cur_end)
                    .is_some_and(|t| t.eq_ignore_ascii_case(sch))
                && check_boundary(cur_end - sch.len())
        });
        let Some(&sch) = matched else {
            break;
        };
        earliest_scheme_is_bearer = sch == "bearer";
        let sch_abs = cur_end - sch.len();
        earliest_scheme_abs = Some(sch_abs);
        scheme_end = sch_abs;
        scheme_count += 1;
    }

    let Some(earliest_abs) = earliest_scheme_abs else {
        return false;
    };
    if earliest_scheme_is_bearer {
        return true;
    }

    let mut cur_end = earliest_abs;
    let mut saw_auth_root = false;
    loop {
        let before = &s[line_start..cur_end];
        let before_ws = before.trim_end_matches([' ', '\t']);
        let next = if let Some((abs, is_auth)) = matches_eq_at_end(cur_end) {
            Some((abs, is_auth))
        } else if let Some((abs, is_auth)) = matches_hdr_at_end(line_start + before_ws.len()) {
            Some((abs, is_auth))
        } else if before_ws.len() < before.len() {
            ["bearer", "basic", "token"].iter().find_map(|&sch| {
                if before_ws.len() >= sch.len() {
                    let sch_abs = line_start + before_ws.len() - sch.len();
                    if s.get(sch_abs..line_start + before_ws.len())
                        .is_some_and(|t| t.eq_ignore_ascii_case(sch))
                        && check_boundary(sch_abs)
                    {
                        return Some((sch_abs, false));
                    }
                }
                None
            })
        } else {
            None
        };
        match next {
            Some((abs, is_auth)) => {
                saw_auth_root |= is_auth;
                cur_end = abs;
            }
            None => break,
        }
    }
    saw_auth_root
}

fn has_redacted_construct_after_newline(after_nl: &str) -> bool {
    let bytes = after_nl.as_bytes();
    for (idx, _) in after_nl.match_indices("[REDACTED]") {
        let after = idx + "[REDACTED]".len();
        // 1. Quoted-delimited `[REDACTED]`
        if idx >= 1 && matches!(bytes[idx - 1], b'"' | b'\'') {
            let has_close_delim = after_nl
                .get(after..)
                .and_then(|rest| rest.chars().next())
                .is_none_or(|c| {
                    matches!(c, '"' | '\'' | '\\' | '}' | ',' | ';' | '&' | '\n' | '\r')
                });
            if has_close_delim {
                return true;
            }
        }
        // 2. `v1.[REDACTED]`
        if idx >= 3
            && &bytes[idx - 3..idx] == b"v1."
            && prev_boundary_char(after_nl, idx - 3)
                .is_none_or(|c| !c.is_alphanumeric() && c != '_')
        {
            return true;
        }
        // 3. Inline-secret-prefixed `[REDACTED]` on the same line
        let line_start = after_nl[..idx].rfind(['\n', '\r']).map_or(0, |r| r + 1);
        if ends_with_inline_secret_prefix_on_line(after_nl, line_start, idx, false) {
            return true;
        }
    }
    // 4. Unredacted `v1.` envelope (symmetric with #2 `v1.[REDACTED]`)
    contains_unredacted_v1(after_nl)
}

fn ends_with_redacted_inline_prefix(trimmed: &str) -> bool {
    if let Some(before_delim) = trimmed.strip_suffix([':', '=']) {
        return before_delim.ends_with("[REDACTED]");
    }
    for scheme in ["bearer", "basic", "token"] {
        if trimmed.len() > scheme.len()
            && trimmed
                .get(trimmed.len() - scheme.len()..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(scheme))
        {
            let before_scheme = &trimmed[..trimmed.len() - scheme.len()];
            let before_ws = before_scheme.trim_end_matches([' ', '\t']);
            let had_ws = before_ws.len() < before_scheme.len();
            if let Some(before_delim) = before_ws.strip_suffix([':', '=']) {
                if before_delim.ends_with("[REDACTED]") {
                    return true;
                }
            } else if had_ws && before_ws.ends_with("[REDACTED]") {
                return true;
            }
        }
    }
    false
}

fn should_reject_cross_newline_quote(
    s: &str,
    inner_start: usize,
    v_end: usize,
    q: u8,
    is_bare_escaped: bool,
    depth: usize,
    from_step23: bool,
) -> bool {
    let Some(span) = s.get(inner_start..v_end) else {
        return false;
    };
    let Some(first_nl_rel) = span.find(['\n', '\r']) else {
        return false;
    };
    let trimmed = span.trim_end_matches([' ', '\t', '\r', '\n']);
    if ends_with_redacted_inline_prefix(trimmed) {
        return true;
    }
    let last_nl_abs = inner_start + span.rfind(['\n', '\r']).unwrap_or(first_nl_rel);
    {
        let last_line = &s[last_nl_abs + 1..v_end];
        let lbytes = last_line.as_bytes();
        let mut bs = 0usize;
        let mut unclosed_bare_after_prefix = false;
        let mut i = 0usize;
        while i < lbytes.len() {
            if lbytes[i] == b'\\' {
                bs += 1;
                i += 1;
                continue;
            }
            if lbytes[i] == q && !bs.is_multiple_of(2) {
                if unclosed_bare_after_prefix {
                    if bs == 1 || is_bare_escaped_end_delimiter(last_line, i + 1) {
                        unclosed_bare_after_prefix = false;
                    }
                } else {
                    let bs_start = i - bs;
                    if ends_with_inline_secret_prefix_on_line(
                        s,
                        last_nl_abs + 1,
                        last_nl_abs + 1 + bs_start,
                        true,
                    ) {
                        unclosed_bare_after_prefix = true;
                    }
                }
            }
            bs = 0;
            i += 1;
        }
        if unclosed_bare_after_prefix {
            return true;
        }
    }
    let line1_trim = span[..first_nl_rel].trim_matches([' ', '\t']);
    let line1_is_case_a_trunc = line1_trim == "[REDACTED]"
        || (line1_trim.starts_with("[REDACTED]")
            && line1_trim
                .as_bytes()
                .get("[REDACTED]".len())
                .is_some_and(|&b| matches!(b, b'}' | b',' | b';' | b'&')));
    let line1_redacted = if from_step23 {
        line1_is_case_a_trunc
    } else {
        line1_trim.ends_with("[REDACTED]") || line1_is_case_a_trunc
    };
    if line1_redacted {
        let after_nl = &span[first_nl_rel + 1..];
        if after_nl.trim_matches([' ', '\t', '\r', '\n']).is_empty()
            || has_redacted_construct_after_newline(after_nl)
        {
            return true;
        }
        let last_nl_rel = span.rfind(['\n', '\r']).unwrap_or(first_nl_rel);
        if trimmed.len() > last_nl_rel + 1
            && ends_with_inline_secret_prefix_on_line(span, last_nl_rel + 1, trimmed.len(), true)
        {
            return true;
        }
    }
    let is_key_colon = if is_bare_escaped {
        starts_with_bare_escaped_key_colon(s, v_end)
    } else {
        starts_with_quoted_key_colon(s, v_end, q)
    };
    if is_key_colon {
        return true;
    }
    let last_nl_abs = inner_start + span.rfind(['\n', '\r']).unwrap_or(first_nl_rel);
    let mut last_line_trim = s[last_nl_abs + 1..v_end].trim_end_matches([' ', '\t']);
    let had_ws_before_v_end = last_line_trim.len() < s[last_nl_abs + 1..v_end].len();
    if had_ws_before_v_end {
        for sch in ["bearer", "basic", "token"] {
            if last_line_trim.len() > sch.len()
                && last_line_trim.as_bytes()[last_line_trim.len() - sch.len()..]
                    .eq_ignore_ascii_case(sch.as_bytes())
            {
                let before_sch = &last_line_trim[..last_line_trim.len() - sch.len()];
                if before_sch.ends_with([':', '=']) {
                    last_line_trim = before_sch;
                    break;
                }
            }
        }
    }
    if let Some(word_end) = last_line_trim
        .strip_suffix([':', '='])
        .map(|t| last_nl_abs + 1 + t.len())
    {
        let bytes = s.as_bytes();
        let mut word_start = word_end;
        while word_start > last_nl_abs + 1 && is_b64url_byte(bytes[word_start - 1]) {
            word_start -= 1;
        }
        if word_start < word_end && is_inside_v1_envelope_at(s, last_nl_abs + 1, word_start) {
            return true;
        }
    }
    match find_inline_secret_prefix_before_open_quote(s, inner_start, v_end) {
        None => false,
        Some(InlineQuotePrefix::SplitAt(_)) => true,
        Some(InlineQuotePrefix::BearerAfterApiKey(bearer_abs)) => {
            let bearer_line_start = s[inner_start..bearer_abs]
                .rfind(['\n', '\r'])
                .map_or(inner_start, |r| inner_start + r + 1);
            if depth >= MAX_REDACTION_DEPTH || v_end <= bearer_line_start {
                return true;
            }
            let sub_mode = if q == b'"' {
                ScanMode::InsideJsonString
            } else {
                ScanMode::InsideSingleQuotedString
            };
            let (unesc, span_map) = if q == b'"' {
                unescape_json_with_spans(&s[bearer_line_start..v_end])
            } else {
                unescape_single_with_spans(&s[bearer_line_start..v_end])
            };
            let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
            let covered = sub_edits.into_iter().any(|e| {
                let (rs, re) = span_map.map_range(e.start, e.end);
                re > rs
                    && bearer_line_start + rs <= bearer_abs
                    && bearer_line_start + re >= bearer_abs + 6
            });
            !covered
        }
    }
}

fn has_payload_after_inner_end(s: &str, inner_end: usize, quoted_kv_delims: bool) -> bool {
    s.get(inner_end + 1..)
        .and_then(|t| t.chars().next())
        .is_some_and(|c| {
            !c.is_whitespace()
                && !matches!(c, ',' | '}' | ']' | ')' | ';')
                && !(quoted_kv_delims && c == '&')
        })
}

#[allow(clippy::too_many_arguments)]
fn redact_token_at_span(
    s: &str,
    tok_start: usize,
    mode: ScanMode,
    quoted_kv_delims: bool,
    depth: usize,
    scan_limit: Option<usize>,
    pending_case_c_limit: Option<usize>,
    cache: &mut BareLineCache,
    mut edits: Option<&mut Vec<TextEdit>>,
) -> (usize, bool, bool) {
    let scan_end = scan_limit.unwrap_or(s.len()).min(s.len());
    if tok_start >= scan_end {
        return (scan_end, false, false);
    }
    let bytes = s.as_bytes();
    let allow_newlines = mode != ScanMode::TopLevel;
    let q = bytes[tok_start];

    // Case B: Bare escaped quotes (`\"...\"`, `\'...\'`, or odd-backslash `\\\"...`) in all modes
    let bs = bytes[tok_start..]
        .iter()
        .take_while(|&&b| b == b'\\')
        .count();
    if !bs.is_multiple_of(2) && matches!(bytes.get(tok_start + bs), Some(b'"' | b'\'')) {
        let quote = bytes[tok_start + bs];
        let qchar = char::from(quote);
        let inner_start = tok_start + bs + 1;
        if inner_start < scan_end {
            let first = s[inner_start..].chars().next().unwrap();
            if !first.is_whitespace()
                && !matches!(first, ',' | '}' | ']' | ')' | ';')
                && first != qchar
            {
                let is_trunc_stop = |c: char| {
                    (!allow_newlines && matches!(c, '\n' | '\r'))
                        || matches!(c, '}')
                        || c == qchar
                        || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
                };
                if s[inner_start..].starts_with("[REDACTED]")
                    && s[inner_start + "[REDACTED]".len()..]
                        .chars()
                        .next()
                        .is_none_or(is_trunc_stop)
                {
                    return (inner_start + "[REDACTED]".len(), true, false);
                }
                let mut closing =
                    cache.find_closed_bare_escaped_cached(s, inner_start, quote, allow_newlines);
                if let Some(v_end) = closing
                    && allow_newlines
                    && should_reject_cross_newline_quote(
                        s,
                        inner_start,
                        v_end,
                        quote,
                        true,
                        depth,
                        false,
                    )
                {
                    cache.note_cross_newline_bare_reject(s, inner_start, v_end, quote);
                    closing = None;
                }
                if let Some(inner_end) = closing {
                    let is_key_opener = bs == 1
                        && (inner_end == inner_start || bytes[inner_end - 1] != b'\\')
                        && is_bare_sensitive_key_colon_at(s, inner_end, quote);
                    let edit_end = if inner_end >= inner_start + 2
                        && bytes[inner_end - 1] == b'\\'
                        && bytes[inner_end - 2] == b'\\'
                    {
                        inner_end - 2
                    } else {
                        inner_end
                    };
                    if let Some(ref mut e) = edits {
                        emit_edit_if_changed(s, inner_start, edit_end, "[REDACTED]", e);
                    }
                    return (
                        if is_key_opener {
                            inner_end
                        } else {
                            inner_end + 2
                        },
                        false,
                        false,
                    );
                }
                let end = find_bare_truncation_end_until(
                    s,
                    inner_start,
                    scan_end,
                    qchar,
                    quoted_kv_delims,
                );
                if let Some(ref mut e) = edits {
                    let prev_len = e.len();
                    if quote == b'\'' {
                        emit_edit_preserving_sq_escape(s, inner_start, end, "[REDACTED]", e);
                    } else {
                        emit_edit_if_changed(s, inner_start, end, "[REDACTED]", e);
                    }
                    mark_last_edit_unclosed(e, prev_len);
                }
                return (end, end > inner_start, false);
            }
        }
        return (inner_start.min(scan_end), false, false);
    }

    // Case A: Unescaped quotes (`"..."` or `'...'`)
    if matches!(q, b'"' | b'\'') {
        let qchar = char::from(q);
        let inner_start = tok_start + 1;
        if inner_start >= scan_end {
            return (scan_end, false, false);
        }
        let first = s[inner_start..].chars().next().unwrap();
        if first == qchar || first.is_whitespace() || matches!(first, ',' | '}' | ']' | ')' | ';') {
            return (
                if first == qchar {
                    inner_start + 1
                } else {
                    inner_start
                },
                false,
                false,
            );
        }
        let mut closing = cache.find_closed_quote_cached(s, inner_start, q, allow_newlines);
        if let Some(v_end) = closing
            && allow_newlines
            && should_reject_cross_newline_quote(s, inner_start, v_end, q, false, depth, false)
        {
            cache.note_cross_newline_quote_reject(s, inner_start, v_end, q);
            closing = None;
        }
        if let Some(inner_end) = closing {
            let is_key_opener = starts_with_sensitive_quoted_key_colon(s, inner_end, q);
            if !is_key_opener
                && inner_end > inner_start
                && bytes[inner_end - 1] == if q == b'"' { b'\'' } else { b'"' }
            {
                let opp_q = if q == b'"' { b'\'' } else { b'"' };
                let opp_pos = inner_end - 1;
                if is_opp_quote_opener_in_span(s, inner_start, opp_pos, opp_q)
                    && find_inline_secret_prefix_before_open_quote(s, inner_start, opp_pos)
                        .is_some()
                {
                    let mut opp_end_opt =
                        cache.find_closed_quote_cached(s, inner_end, opp_q, allow_newlines);
                    if let Some(oe) = opp_end_opt
                        && allow_newlines
                        && should_reject_cross_newline_quote(
                            s, inner_end, oe, opp_q, false, depth, false,
                        )
                    {
                        cache.note_cross_newline_quote_reject(s, inner_end, oe, opp_q);
                        opp_end_opt = None;
                    }
                    let is_stop_opp = |cursor: usize, c: char, backslashes: usize| {
                        matches!(c, '\n' | '\r' | '}')
                            || (mode == ScanMode::TopLevel
                                && opp_q == b'\''
                                && c == '"'
                                && backslashes.is_multiple_of(2)
                                && cursor > inner_end
                                && bytes.get(cursor + 1).is_none_or(|&nb| {
                                    nb.is_ascii_whitespace()
                                        || matches!(nb, b',' | b'}' | b']' | b';' | b'&')
                                }))
                            || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
                    };
                    if let Some(opp_end) = opp_end_opt
                        && opp_end > inner_end
                    {
                        let mut later_end =
                            cache.find_closed_quote_cached(s, opp_end + 1, q, allow_newlines);
                        if let Some(le) = later_end
                            && allow_newlines
                            && should_reject_cross_newline_quote(
                                s,
                                inner_start,
                                le,
                                q,
                                false,
                                depth,
                                false,
                            )
                        {
                            cache.note_cross_newline_quote_reject(s, inner_start, le, q);
                            later_end = None;
                        }
                        if let Some(le) = later_end {
                            let is_key_opener_le = starts_with_sensitive_quoted_key_colon(s, le, q);
                            if let Some(ref mut e) = edits {
                                emit_paired_quote_edit(s, inner_start, le, q, e);
                            }
                            return (if is_key_opener_le { le } else { le + 1 }, false, false);
                        }
                        let is_stop = |cursor: usize, c: char, backslashes: usize| {
                            matches!(c, '\n' | '\r' | '}')
                                || (mode == ScanMode::TopLevel
                                    && q == b'\''
                                    && c == '"'
                                    && backslashes.is_multiple_of(2)
                                    && cursor > inner_start
                                    && bytes.get(cursor + 1).is_none_or(|&nb| {
                                        nb.is_ascii_whitespace()
                                            || matches!(nb, b',' | b'}' | b']' | b';' | b'&')
                                    }))
                                || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
                        };
                        let end = find_truncation_end_skipping_redacted_until(
                            s,
                            opp_end + 1,
                            scan_end,
                            is_stop,
                        );
                        if let Some(ref mut e) = edits {
                            let prev_len = e.len();
                            emit_edit_if_changed(s, inner_start, end, "[REDACTED]", e);
                            mark_last_edit_unclosed(e, prev_len);
                        }
                        return (end, end > inner_start, false);
                    } else if opp_end_opt.is_none()
                        && has_payload_after_inner_end(s, inner_end, quoted_kv_delims)
                    {
                        let mut later_end =
                            cache.find_closed_quote_cached(s, inner_end + 1, q, allow_newlines);
                        if let Some(le) = later_end
                            && allow_newlines
                            && should_reject_cross_newline_quote(
                                s,
                                inner_start,
                                le,
                                q,
                                false,
                                depth,
                                false,
                            )
                        {
                            cache.note_cross_newline_quote_reject(s, inner_start, le, q);
                            later_end = None;
                        }
                        if let Some(le) = later_end {
                            let is_key_opener_le = starts_with_sensitive_quoted_key_colon(s, le, q);
                            if let Some(ref mut e) = edits {
                                emit_paired_quote_edit(s, inner_start, le, q, e);
                            }
                            return (if is_key_opener_le { le } else { le + 1 }, false, false);
                        }
                        let end = find_truncation_end_skipping_redacted_until(
                            s,
                            inner_end,
                            scan_end,
                            is_stop_opp,
                        );
                        if let Some(ref mut e) = edits {
                            let prev_len = e.len();
                            emit_edit_if_changed(s, inner_start, end, "[REDACTED]", e);
                            mark_last_edit_unclosed(e, prev_len);
                        }
                        return (end.max(inner_start), end > inner_start, false);
                    }
                }
            }
            if let Some(ref mut e) = edits {
                emit_paired_quote_edit(s, inner_start, inner_end, q, e);
            }
            return (
                if is_key_opener {
                    inner_end
                } else {
                    inner_end + 1
                },
                false,
                false,
            );
        }
        let is_stop = |cursor: usize, c: char, backslashes: usize| {
            matches!(c, '\n' | '\r' | '}')
                || (mode == ScanMode::TopLevel
                    && q == b'\''
                    && c == '"'
                    && backslashes.is_multiple_of(2)
                    && cursor > inner_start
                    && bytes.get(cursor + 1).is_none_or(|&nb| {
                        nb.is_ascii_whitespace() || matches!(nb, b',' | b'}' | b']' | b';' | b'&')
                    }))
                || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
        };
        if s[inner_start..].starts_with("[REDACTED]")
            && s[inner_start + "[REDACTED]".len()..]
                .chars()
                .next()
                .is_none_or(|c| is_stop(inner_start + "[REDACTED]".len(), c, 0))
        {
            return (inner_start + "[REDACTED]".len(), true, false);
        }
        let end = if mode != ScanMode::TopLevel && !quoted_kv_delims && scan_limit.is_none() {
            if let Some((len_c, cs, ce)) = cache.unclosed_trunc_nl_brace
                && len_c == scan_end
                && inner_start >= cs
                && inner_start <= ce
            {
                ce
            } else {
                let res =
                    find_truncation_end_skipping_redacted_until(s, inner_start, scan_end, is_stop);
                cache.unclosed_trunc_nl_brace = Some((scan_end, inner_start, res));
                res
            }
        } else {
            find_truncation_end_skipping_redacted_until(s, inner_start, scan_end, is_stop)
        };
        if let Some(ref mut e) = edits {
            let prev_len = e.len();
            emit_edit_if_changed(s, inner_start, end, "[REDACTED]", e);
            mark_last_edit_unclosed(e, prev_len);
        }
        return (end, end > inner_start, false);
    }

    // Case C: Unquoted token
    let case_c_limit = pending_case_c_limit.map_or(scan_end, |pl| pl.min(scan_end));
    let tok_end = find_unquoted_token_end_until(s, tok_start, case_c_limit, mode);
    if let Some(ref mut e) = edits {
        emit_edit_preserving_sq_escape(s, tok_start, tok_end, "[REDACTED]", e);
    }
    let hit_pending_limit = pending_case_c_limit.is_some_and(|pl| pl < scan_end && tok_end == pl);
    if scan_limit.is_none() && !hit_pending_limit && tok_end < case_c_limit {
        let quote_pos = case_c_chain_quote_pos(s, tok_start, tok_end, allow_newlines);
        if quote_pos < case_c_limit
            && is_quote_or_bare_escaped_quote_at(s, quote_pos)
            && find_inline_secret_prefix_before_open_quote(s, tok_start, quote_pos).is_some()
        {
            return redact_token_at_span(
                s, quote_pos, mode, false, depth, scan_limit, None, cache, edits,
            );
        }
    }
    (
        tok_end.max(next_char_boundary(s, tok_start)),
        tok_end > tok_start,
        hit_pending_limit,
    )
}

fn match_v1_envelope_end_impl(
    s: &str,
    start: usize,
    mode: ScanMode,
    allow_quote_ext: bool,
) -> Option<usize> {
    if !s[start..].starts_with("v1.") {
        return None;
    }
    if prev_boundary_char(s, start).is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut cursor = start + 3;
    let mut seg_lens = [0usize; 3];
    let mut seg_all_digits = [false; 3];

    for seg_idx in 0..3 {
        let seg_start = cursor;
        while cursor < bytes.len() && is_b64url_byte(bytes[cursor]) {
            cursor += 1;
        }
        let len = cursor - seg_start;
        if len == 0 {
            return None;
        }
        seg_lens[seg_idx] = len;
        seg_all_digits[seg_idx] = bytes[seg_start..cursor].iter().all(u8::is_ascii_digit);
        if seg_idx < 2 {
            if cursor >= bytes.len() || bytes[cursor] != b'.' {
                return None;
            }
            cursor += 1;
        }
    }

    // Reject 5+ dot-separated identifiers (e.g., v1.2.3.4.5, v1.a.b.v1.[REDACTED], v1.a.b.c.[REDACTED])
    if bytes.get(cursor) == Some(&b'.')
        && (bytes.get(cursor + 1).is_some_and(|&b| is_b64url_byte(b))
            || s[cursor + 1..].starts_with("[REDACTED]"))
    {
        return None;
    }

    // Reject short all-digit version tuples (e.g., v1.2.3.4)
    if seg_all_digits.iter().all(|&d| d) && seg_lens.iter().all(|&l| l < 4) {
        return None;
    }

    let mut end = cursor;
    // Preserve hostile mid-token escaped-quote continuation inside decoded string payloads (e.g., `v1.aaaa.bbbb.cccc\"SECRET_2`)
    if matches!(
        mode,
        ScanMode::InsideJsonString | ScanMode::InsideSingleQuotedString
    ) && ((allow_quote_ext && matches!(bytes.get(cursor), Some(b'"' | b'\'')))
        || (!allow_quote_ext && bytes.get(cursor) == Some(&b'\'')))
        && let Some(after_q) = s.get(cursor + 1..)
        && after_q.chars().next().is_some_and(|c| {
            !c.is_whitespace() && !matches!(c, ',' | ';' | '&' | '{' | '}' | ']' | ')')
        })
        && should_stop_case_c_quote(s, cursor, 0, mode, &mut 0).is_none()
    {
        if allow_quote_ext {
            end = find_unquoted_token_end(s, cursor + 1, mode);
            if let Some(brace) = s[cursor + 1..end].find('{') {
                end = cursor + 1 + brace;
            }
        } else {
            let mut c_end = cursor + 1;
            let mut bs = 0usize;
            let mut checked_quote_run_until = 0usize;
            while c_end < bytes.len() {
                if s[c_end..].starts_with("[REDACTED]") {
                    c_end += "[REDACTED]".len();
                    bs = 0;
                    if c_end < bytes.len() && starts_with_inline_secret_trigger(s, c_end, mode) {
                        break;
                    }
                    continue;
                }
                let ch = s[c_end..].chars().next().unwrap();
                if ch == '"' && bs.is_multiple_of(2) {
                    break;
                }
                if ch == '\'' && bs.is_multiple_of(2) && is_single_quote_opener(s, c_end, false) {
                    break;
                }
                if matches!(ch, '"' | '\'')
                    && let Some(stop) =
                        should_stop_case_c_quote(s, c_end, bs, mode, &mut checked_quote_run_until)
                {
                    c_end = stop.max(cursor + 1);
                    break;
                }
                if ch == '\\' {
                    bs += 1;
                    c_end += 1;
                    continue;
                }
                if ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | '{' | '}' | ']') {
                    break;
                }
                bs = 0;
                c_end += ch.len_utf8();
            }
            end = c_end;
        }
    }

    Some(end)
}

fn scan_v1_envelope(
    s: &str,
    start: usize,
    mode: ScanMode,
    pending_limit: Option<usize>,
    edits: &mut Vec<TextEdit>,
) -> Option<(usize, bool)> {
    let end_unclamped = match_v1_envelope_end_impl(s, start, mode, true)?;
    let (end, hit_pending_limit) = if let Some(pl) = pending_limit
        && end_unclamped > pl
        && pl < s.len()
    {
        (pl, true)
    } else {
        (end_unclamped, false)
    };
    emit_edit_preserving_sq_escape(s, start, end, "v1.[REDACTED]", edits);
    Some((end, hit_pending_limit))
}

#[allow(clippy::too_many_arguments)]
fn push_mapped_edits(
    raw_slice: &str,
    unesc: &str,
    raw_offset: usize,
    span_map: &SpanMap,
    sub_edits: Vec<TextEdit>,
    mode: ScanMode,
    is_bare_escaped_sq: bool,
    edits: &mut Vec<TextEdit>,
) {
    let bytes = raw_slice.as_bytes();
    let u_bytes = unesc.as_bytes();
    for e in sub_edits {
        let (rs, mut re) = span_map.map_range(e.start, e.end);
        let mut rep = json_escape_fragment(&e.replacement, mode);
        if re > rs && e.end <= u_bytes.len() {
            let unesc_bs = count_trailing_bs(&u_bytes[..e.end]);
            match mode {
                ScanMode::InsideJsonString => {
                    if bytes.get(re) == Some(&b'\'') {
                        if unesc_bs.is_multiple_of(2) {
                            if bytes[re - 1] == b'\\' {
                                let raw_bs = count_trailing_bs(&bytes[..re]);
                                if !raw_bs.is_multiple_of(2) {
                                    re += 1;
                                    rep.push_str("\\u0027");
                                }
                            }
                        } else if bytes[re - 1] == b'\\' {
                            re -= 1;
                        } else if re >= rs + 6 && &bytes[re - 6..re] == b"\\u005c" {
                            re -= 6;
                        }
                    } else if bytes.get(re..re + 6) == Some(b"\\u0027")
                        && !unesc_bs.is_multiple_of(2)
                    {
                        if bytes[re - 1] == b'\\' {
                            re -= 1;
                        } else if re >= rs + 6 && &bytes[re - 6..re] == b"\\u005c" {
                            re -= 6;
                        }
                    } else if bytes.get(re) == Some(&b'\\') && bytes.get(re + 1) == Some(&b'"') {
                        if unesc_bs.is_multiple_of(2) {
                            if unesc_bs >= 2 {
                                let keep_json_dq = is_bare_escaped_end_delimiter(raw_slice, re + 2)
                                    && e.paired_dq_open.is_some_and(|open_u| {
                                        let (ors, ore) = span_map.map_range(open_u, open_u + 1);
                                        ore - ors == 2
                                            && raw_slice.get(ors..ore) == Some("\\\"")
                                            && (ors == 0 || bytes[ors - 1] != b'\\')
                                    });
                                if !keep_json_dq {
                                    re += 2;
                                    rep.push_str("\\u0022");
                                }
                            }
                        } else if re >= rs + 2 && &bytes[re - 2..re] == b"\\\\" {
                            re -= 2;
                        } else if re >= rs + 6 && &bytes[re - 6..re] == b"\\u005c" {
                            re -= 6;
                        }
                    } else if bytes.get(re) == Some(&b'"') {
                        if unesc_bs.is_multiple_of(2) {
                            if unesc_bs >= 2 {
                                re += 1;
                                rep.push_str("\\u0022");
                            }
                        } else if re >= rs + 2 && &bytes[re - 2..re] == b"\\\\" {
                            re -= 2;
                        } else if re >= rs + 6 && &bytes[re - 6..re] == b"\\u005c" {
                            re -= 6;
                        }
                    } else if bytes.get(re..re + 6) == Some(b"\\u0022")
                        && !unesc_bs.is_multiple_of(2)
                    {
                        if re >= rs + 2 && &bytes[re - 2..re] == b"\\\\" {
                            re -= 2;
                        } else if re >= rs + 6 && &bytes[re - 6..re] == b"\\u005c" {
                            re -= 6;
                        }
                    }
                }
                ScanMode::InsideSingleQuotedString => {
                    if bytes.get(re) == Some(&b'"') {
                        if unesc_bs.is_multiple_of(2) {
                            if bytes[re - 1] == b'\\' {
                                let raw_bs = count_trailing_bs(&bytes[..re]);
                                if !raw_bs.is_multiple_of(2) {
                                    re -= raw_bs.min(re - rs);
                                }
                            }
                        } else if bytes[re - 1] == b'\\' {
                            re -= 1;
                        }
                    } else if bytes.get(re) == Some(&b'\'') {
                        if !unesc_bs.is_multiple_of(2)
                            && re >= rs + 2
                            && &bytes[re - 2..re] == b"\\\\"
                        {
                            re -= 2;
                        }
                    } else if bytes.get(re) == Some(&b'\\') && bytes.get(re + 1) == Some(&b'\'') {
                        if unesc_bs.is_multiple_of(2) {
                            if unesc_bs >= 2 && is_bare_escaped_sq {
                                re += 2;
                                rep.push('\'');
                            }
                        } else if re >= rs + 2 && &bytes[re - 2..re] == b"\\\\" {
                            re -= 2;
                        }
                    }
                }
                ScanMode::TopLevel => {}
            }
        }
        if re > rs && raw_slice[rs..re] != rep {
            edits.push(TextEdit {
                start: raw_offset + rs,
                end: raw_offset + re,
                replacement: rep,
                preserve_trailing_sq_escape: e.preserve_trailing_sq_escape,
                paired_dq_open: None,
                from_unclosed_quote: e.from_unclosed_quote,
            });
        }
    }
}

fn find_colon_after_key(
    s: &str,
    after_quote: usize,
    inner: &str,
    q: u8,
) -> Option<(usize, String)> {
    let bytes = s.as_bytes();
    let horiz = skip_horiz_ws(s, after_quote);
    if bytes.get(horiz) == Some(&b':') {
        let (k, _) = if q == b'"' {
            unescape_json_with_spans(inner)
        } else {
            unescape_single_with_spans(inner)
        };
        if k == "[REDACTED]" {
            return None;
        }
        return Some((horiz, k.into_owned()));
    }
    let json_ws = skip_json_ws(s, after_quote);
    if json_ws > horiz && bytes.get(json_ws) == Some(&b':') {
        let (k, _) = if q == b'"' {
            unescape_json_with_spans(inner)
        } else {
            unescape_single_with_spans(inner)
        };
        if !k.is_empty()
            && k != "[REDACTED]"
            && !k.chars().any(char::is_whitespace)
            && !k.contains('=')
            && !k.contains(':')
            && !k.starts_with("v1.")
        {
            return Some((json_ws, k.into_owned()));
        }
    }
    None
}

fn redact_sensitive_quoted_value(
    input: &str,
    val_start: usize,
    mode: ScanMode,
    depth: usize,
    cache: &mut BareLineCache,
    edits: &mut Vec<TextEdit>,
) -> usize {
    let allow_newlines = mode != ScanMode::TopLevel;
    let q_val = input.as_bytes()[val_start];
    let v_inner = val_start + 1;
    let mut closing = cache.find_closed_quote_cached(input, v_inner, q_val, allow_newlines);
    if let Some(v_end) = closing
        && allow_newlines
        && should_reject_cross_newline_quote(input, v_inner, v_end, q_val, false, depth, false)
    {
        cache.note_cross_newline_quote_reject(input, v_inner, v_end, q_val);
        closing = None;
    }
    if let Some(v_end) = closing {
        emit_paired_quote_edit(input, v_inner, v_end, q_val, edits);
        let is_key_opener = starts_with_sensitive_quoted_key_colon(input, v_end, q_val);
        return if is_key_opener { v_end } else { v_end + 1 };
    }
    let bytes = input.as_bytes();
    let is_stop = |cursor: usize, c: char, backslashes: usize| {
        matches!(c, '\n' | '\r' | '}')
            || (mode == ScanMode::TopLevel
                && q_val == b'\''
                && c == '"'
                && backslashes.is_multiple_of(2)
                && cursor > v_inner
                && bytes.get(cursor + 1).is_none_or(|&nb| {
                    nb.is_ascii_whitespace() || matches!(nb, b',' | b'}' | b']' | b';' | b'&')
                }))
    };
    if input[v_inner..].starts_with("[REDACTED]")
        && input[v_inner + "[REDACTED]".len()..]
            .chars()
            .next()
            .is_none_or(|c| is_stop(v_inner + "[REDACTED]".len(), c, 0))
    {
        return v_inner + "[REDACTED]".len();
    }
    let trunc_end =
        find_truncation_end_skipping_redacted_until(input, v_inner, input.len(), is_stop);
    let prev_len = edits.len();
    emit_edit_if_changed(input, v_inner, trunc_end, "[REDACTED]", edits);
    mark_last_edit_unclosed(edits, prev_len);
    trunc_end.max(v_inner)
}

fn redact_sensitive_bare_escaped_value(
    input: &str,
    val_start: usize,
    bs: usize,
    mode: ScanMode,
    depth: usize,
    cache: &mut BareLineCache,
    edits: &mut Vec<TextEdit>,
) -> usize {
    let allow_newlines = mode != ScanMode::TopLevel;
    let q_val = input.as_bytes()[val_start + bs];
    let v_inner = val_start + bs + 1;
    let mut closing = cache.find_closed_bare_escaped_cached(input, v_inner, q_val, allow_newlines);
    if let Some(v_end) = closing
        && allow_newlines
        && should_reject_cross_newline_quote(input, v_inner, v_end, q_val, true, depth, false)
    {
        cache.note_cross_newline_bare_reject(input, v_inner, v_end, q_val);
        closing = None;
    }
    if let Some(v_end) = closing {
        let bytes = input.as_bytes();
        let edit_end = if bs >= 3
            && v_end >= v_inner + 2
            && bytes[v_end - 1] == b'\\'
            && bytes[v_end - 2] == b'\\'
        {
            v_end - 2
        } else {
            v_end
        };
        emit_edit_if_changed(input, v_inner, edit_end, "[REDACTED]", edits);
        return v_end + 2;
    }
    let trunc_end =
        find_bare_truncation_end_until(input, v_inner, input.len(), char::from(q_val), false);
    let prev_len = edits.len();
    if q_val == b'\'' {
        emit_edit_preserving_sq_escape(input, v_inner, trunc_end, "[REDACTED]", edits);
    } else {
        emit_edit_if_changed(input, v_inner, trunc_end, "[REDACTED]", edits);
    }
    mark_last_edit_unclosed(edits, prev_len);
    trunc_end.max(v_inner)
}

fn redact_non_sensitive_key_inner(
    input: &str,
    inner_start: usize,
    inner_end: usize,
    q: u8,
    depth: usize,
    is_bare_escaped_sq: bool,
    edits: &mut Vec<TextEdit>,
) {
    if depth < MAX_REDACTION_DEPTH && inner_end > inner_start {
        let sub_mode = if q == b'"' {
            ScanMode::InsideJsonString
        } else {
            ScanMode::InsideSingleQuotedString
        };
        let raw_slice = &input[inner_start..inner_end];
        let (unesc, span_map) = if q == b'"' {
            unescape_json_with_spans(raw_slice)
        } else {
            unescape_single_with_spans(raw_slice)
        };
        let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
        push_mapped_edits(
            raw_slice,
            &unesc,
            inner_start,
            &span_map,
            sub_edits,
            sub_mode,
            is_bare_escaped_sq,
            edits,
        );
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingBare {
    open_pos: usize,
    inner_start: usize,
    inner_end: usize,
    q: u8,
    reject_standalone: bool,
    edits_start_idx: usize,
}

fn find_unquoted_token_end_memoized(
    s: &str,
    start: usize,
    mode: ScanMode,
    raw_top_sm: Option<&SpanMap>,
    prev_case_c: &mut Option<(usize, usize)>,
) -> usize {
    let end = s.len();
    let mut cursor = start;
    let mut body_start = start;
    let mut backslashes = 0usize;
    let mut checked_quote_run_until = 0usize;
    if s[cursor..end].starts_with("[REDACTED]") {
        cursor += "[REDACTED]".len();
        let raw_opp_quote = (mode == ScanMode::InsideJsonString && s[cursor..].starts_with('\''))
            || (mode == ScanMode::InsideSingleQuotedString && s[cursor..].starts_with('"'));
        let rest = s[cursor..].trim_start_matches('\\');
        let bs = s[cursor..].len() - rest.len();
        if rest.is_empty()
            || (rest.starts_with(['"', '\''])
                && (mode == ScanMode::TopLevel
                    || raw_opp_quote
                    || bs == 0
                    || (raw_top_sm.is_some() && bs == 0 && {
                        let (rs, re) = raw_top_sm.unwrap().map_range(cursor, cursor + 1);
                        re - rs == 1
                    })
                    || rest[1..].chars().next().is_none_or(|c| {
                        c.is_whitespace()
                            || matches!(c, ',' | ';' | '&' | '}' | ']' | ':' | '"' | '\'')
                    })
                    || should_stop_case_c_quote(s, cursor + bs, bs, mode, &mut 0).is_some()))
        {
            return cursor;
        }
        if cursor < end && starts_with_inline_secret_trigger(s, cursor, mode) {
            return cursor;
        }
        body_start = cursor;
    }
    let can_memo = body_start == start || s.as_bytes().get(body_start - 1) != Some(&b'\\');
    if can_memo
        && let Some((ps, pe)) = *prev_case_c
        && body_start >= ps
        && body_start < pe
    {
        return pe;
    }
    while cursor < end {
        if backslashes == 0
            && can_memo
            && let Some((ps, pe)) = *prev_case_c
            && cursor >= ps
            && cursor < pe
        {
            *prev_case_c = Some((body_start, pe));
            return pe;
        }
        if s[cursor..end].starts_with("[REDACTED]") {
            cursor += "[REDACTED]".len();
            backslashes = 0;
            if cursor < end && starts_with_inline_secret_trigger(s, cursor, mode) {
                if can_memo && cursor > body_start {
                    *prev_case_c = Some((body_start, cursor));
                }
                return cursor;
            }
            continue;
        }
        let ch = s[cursor..].chars().next().unwrap();
        if ch == '\\' {
            backslashes += 1;
            cursor += 1;
            continue;
        }
        if let Some(sm) = raw_top_sm
            && backslashes.is_multiple_of(2)
            && (ch == '"' || ch == '\'')
        {
            let (rs, re) = sm.map_range(cursor, cursor + 1);
            if re - rs == 1 {
                if can_memo && cursor > body_start {
                    *prev_case_c = Some((body_start, cursor));
                }
                return cursor;
            }
            if re - rs == 2 {
                let after_q = cursor + 1;
                let stop_bare_q = after_q >= end
                    || s[after_q..end].chars().next().is_none_or(|c| {
                        c.is_whitespace() || matches!(c, ',' | ';' | '&' | '}' | ']' | '"' | '\'')
                    });
                if stop_bare_q {
                    if can_memo && cursor > body_start {
                        *prev_case_c = Some((body_start, cursor));
                    }
                    return cursor;
                }
            }
        }
        if mode != ScanMode::TopLevel
            && (ch == '"' || ch == '\'')
            && let Some(stop) =
                should_stop_case_c_quote(s, cursor, backslashes, mode, &mut checked_quote_run_until)
        {
            if can_memo && stop > body_start {
                *prev_case_c = Some((body_start, stop));
            }
            return stop;
        }
        if ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | '}' | ']') {
            if can_memo && cursor > body_start {
                *prev_case_c = Some((body_start, cursor));
            }
            return cursor;
        }
        backslashes = 0;
        cursor += ch.len_utf8();
    }
    if can_memo && end > body_start {
        *prev_case_c = Some((body_start, end));
    }
    end
}

#[allow(clippy::too_many_arguments)]
fn is_unesc_unblocked_memoized(
    unesc: &str,
    span_map: &SpanMap,
    u_start: usize,
    sub_mode: ScanMode,
    sub_depth: usize,
    unesc_cache: &mut BareLineCache,
    visited_memo: &mut [u8],
    prev_case_c: &mut Option<(usize, usize)>,
) -> bool {
    let u_bytes = unesc.as_bytes();
    let mut u_pos = u_start;
    let mut backslashes = 0usize;
    let mut just_redacted_at: Option<usize> = None;
    let mut path: Vec<usize> = Vec::new();
    let mut found_blocker = false;

    while u_pos < unesc.len() {
        let b = u_bytes[u_pos];
        let ch = unesc[u_pos..].chars().next().unwrap();
        let clean_state = backslashes == 0 && !(ch == '\'' && just_redacted_at == Some(u_pos));
        if clean_state && visited_memo[u_pos] != 0 {
            found_blocker = visited_memo[u_pos] == 1;
            break;
        }
        if clean_state {
            path.push(u_pos);
        }

        if ch == '{'
            || (ch == '"' && backslashes.is_multiple_of(2))
            || (ch == '\''
                && (backslashes.is_multiple_of(2)
                    || (sub_mode == ScanMode::InsideSingleQuotedString && {
                        let (rs, re) = span_map.map_range(u_pos, u_pos + 1);
                        re - rs == 1
                    }))
                && is_single_quote_opener(unesc, u_pos, just_redacted_at == Some(u_pos)))
        {
            if ch == '"' && unesc[u_pos..].starts_with("\"[REDACTED]\"") && {
                let (r1s, r1e) = span_map.map_range(u_pos, u_pos + 1);
                let (r2s, r2e) = span_map.map_range(u_pos + 11, u_pos + 12);
                r1e - r1s > 2 && r2e - r2s > 2
            } {
                just_redacted_at = None;
                u_pos += 12;
                backslashes = 0;
                continue;
            }
            found_blocker = true;
            break;
        }

        if b == b'\\'
            && backslashes.is_multiple_of(2)
            && is_skipped_unicode_escape(u_bytes, u_pos, unesc.len(), sub_mode)
        {
            u_pos += 6;
            backslashes = 0;
            continue;
        }

        if b == b'\\'
            && backslashes.is_multiple_of(2)
            && sub_depth < MAX_REDACTION_DEPTH
            && let Some(&q_in) = u_bytes.get(u_pos + 1)
            && matches!(q_in, b'"' | b'\'')
        {
            let inner_u = u_pos + 2;
            if let Some((inner_end_u, _)) =
                unesc_cache.next_strict_closer(unesc, inner_u, q_in, true)
                && find_colon_after_key(unesc, inner_end_u + 2, &unesc[inner_u..inner_end_u], q_in)
                    .is_none()
            {
                let (raw_b, crossed, _) = unesc_cache.next_raw_blocker_info(
                    unesc,
                    inner_u,
                    q_in,
                    sub_mode,
                    sub_depth,
                    inner_end_u,
                    inner_end_u,
                );
                if !crossed
                    && inner_end_u < raw_b
                    && find_inline_secret_prefix_before_open_quote(unesc, inner_u, inner_end_u)
                        .is_none()
                {
                    just_redacted_at = None;
                    u_pos = inner_end_u + 2;
                    backslashes = 0;
                    continue;
                }
            }
        }

        if b == b'v'
            && let Some(v_end) = match_v1_envelope_end_impl(unesc, u_pos, sub_mode, false)
        {
            just_redacted_at = Some(v_end);
            u_pos = v_end.max(u_pos + 1);
            backslashes = 0;
            continue;
        }

        if let Some((tok_start, quoted_kv_delims)) =
            match_inline_secret_value_start(unesc, u_pos, true)
        {
            if tok_start < unesc.len() {
                let tb = u_bytes[tok_start];
                if (tb == b'"' || (tb == b'\'' && is_single_quote_opener(unesc, tok_start, false)))
                    && {
                        let (r_pos, r_end) = span_map.map_range(tok_start, tok_start + 1);
                        r_end - r_pos <= 2
                    }
                {
                    found_blocker = true;
                    break;
                }
                let bs_u = u_bytes[tok_start..]
                    .iter()
                    .take_while(|&&b| b == b'\\')
                    .count();
                if tok_start + bs_u < unesc.len()
                    && matches!(u_bytes.get(tok_start + bs_u), Some(b'"' | b'\''))
                    && ((bs_u >= 2 && bs_u.is_multiple_of(2))
                        || (sub_mode == ScanMode::InsideSingleQuotedString
                            && u_bytes[tok_start + bs_u] == b'\''))
                {
                    let (r_pos, r_end) = span_map.map_range(tok_start + bs_u, tok_start + bs_u + 1);
                    if (sub_mode == ScanMode::InsideSingleQuotedString
                        && u_bytes[tok_start + bs_u] == b'\''
                        && r_end - r_pos == 1)
                        || (bs_u >= 2 && bs_u.is_multiple_of(2) && r_end - r_pos <= 2)
                    {
                        found_blocker = true;
                        break;
                    }
                }
            }
            let outer_q = match sub_mode {
                ScanMode::InsideJsonString => b'"',
                ScanMode::InsideSingleQuotedString => b'\'',
                ScanMode::TopLevel => 0,
            };
            let (is_case_a_or_b, is_case_b_same_q, case_b_inner) = if tok_start < unesc.len() {
                let bs = u_bytes[tok_start..]
                    .iter()
                    .take_while(|&&b| b == b'\\')
                    .count();
                let is_case_b = !bs.is_multiple_of(2)
                    && matches!(u_bytes.get(tok_start + bs), Some(b'"' | b'\''));
                let is_case_a = matches!(u_bytes[tok_start], b'"' | b'\'');
                (
                    is_case_b || is_case_a,
                    is_case_b && u_bytes.get(tok_start + bs) == Some(&outer_q),
                    tok_start + bs + 1,
                )
            } else {
                (false, false, tok_start)
            };
            let (next_u, will_end_with_redacted) = if is_case_a_or_b {
                let (nu, wer, _) = redact_token_at_span(
                    unesc,
                    tok_start,
                    sub_mode,
                    quoted_kv_delims,
                    sub_depth,
                    None,
                    None,
                    unesc_cache,
                    None,
                );
                if wer
                    && is_case_b_same_q
                    && nu == unesc.len()
                    && unesc.get(case_b_inner..) != Some("[REDACTED]")
                {
                    found_blocker = true;
                    break;
                }
                (nu, wer)
            } else if tok_start < unesc.len() {
                let tok_end =
                    find_unquoted_token_end_memoized(unesc, tok_start, sub_mode, None, prev_case_c);
                match chain_case_c_quote_end_in_unesc(
                    unesc,
                    span_map,
                    tok_start,
                    tok_end,
                    sub_mode,
                    sub_depth,
                    unesc_cache,
                ) {
                    Ok((nu, wer)) => (nu, wer),
                    Err(_) => {
                        found_blocker = true;
                        break;
                    }
                }
            } else {
                (unesc.len(), false)
            };
            just_redacted_at = will_end_with_redacted.then_some(next_u);
            u_pos = next_u.max(u_pos + 1);
            backslashes = 0;
            continue;
        }

        if b.is_ascii_alphanumeric() || b == b'_' {
            u_pos += 1;
            while u_pos < unesc.len()
                && (u_bytes[u_pos].is_ascii_alphanumeric() || u_bytes[u_pos] == b'_')
            {
                u_pos += 1;
            }
            backslashes = 0;
        } else {
            if ch == '\\' {
                backslashes += 1;
            } else {
                backslashes = 0;
            }
            u_pos += ch.len_utf8();
        }
    }

    let mark = if found_blocker { 1u8 } else { 2u8 };
    for u in path {
        visited_memo[u] = mark;
    }
    !found_blocker
}

fn map_raw_to_unesc(span_map: &SpanMap, raw_pos: usize) -> usize {
    match span_map {
        SpanMap::Identity => raw_pos,
        SpanMap::Mapped(entries) => {
            let idx = entries.partition_point(|&(_, r)| r < raw_pos);
            entries
                .get(idx)
                .map_or_else(|| entries.last().map_or(0, |&(u, _)| u), |&(u, _)| u)
        }
    }
}

fn reconcile_bare_group(
    stack: &mut Vec<PendingBare>,
    other_stack: &mut Vec<PendingBare>,
    input: &str,
    mode: ScanMode,
    depth: usize,
    pos: &mut usize,
    edits: &mut Vec<TextEdit>,
) -> bool {
    let target_end = stack.last().unwrap().inner_end;
    let mut group = Vec::new();
    while stack.last().is_some_and(|p| p.inner_end == target_end) {
        group.push(stack.pop().unwrap());
    }
    group.reverse();
    let q = group[0].q;
    let base_idx = group[0].edits_start_idx;

    if edits[base_idx..].iter().any(|e| {
        (e.start < target_end + 2 && e.end > target_end)
            || (e.end == target_end && e.replacement.ends_with('\\'))
    }) {
        return false;
    }

    let rel_split = edits[base_idx..].partition_point(|e| e.end <= target_end);
    let split_idx = base_idx + rel_split;
    if split_idx == base_idx {
        return false;
    }
    let in_span_edits = &edits[base_idx..split_idx];
    let max_edit_end = in_span_edits.last().unwrap().end;

    // Build `mid_full` once for `[group[0].inner_start..target_end]` and map each `p.inner_start`.
    let mut mid_full = String::with_capacity(target_end - group[0].inner_start);
    let mut mid_starts: Vec<Option<usize>> = vec![None; group.len()];
    let mut cursor = group[0].inner_start;
    let mut g_idx = 0usize;
    let mut prev_ended_with_bs_at: Option<usize> = None;

    for e in in_span_edits {
        while g_idx < group.len() && group[g_idx].inner_start <= e.start {
            let p = &group[g_idx];
            let bs_broken = prev_ended_with_bs_at == Some(p.open_pos);
            if !bs_broken && max_edit_end > p.inner_start {
                mid_starts[g_idx] = Some(mid_full.len() + (p.inner_start - cursor));
            }
            g_idx += 1;
        }
        while g_idx < group.len() && group[g_idx].open_pos < e.end {
            g_idx += 1;
        }
        mid_full.push_str(&input[cursor..e.start]);
        mid_full.push_str(&e.replacement);
        prev_ended_with_bs_at = e.replacement.ends_with('\\').then_some(e.end);
        cursor = e.end;
    }
    while g_idx < group.len() {
        let p = &group[g_idx];
        let bs_broken = prev_ended_with_bs_at == Some(p.open_pos);
        if !bs_broken && max_edit_end > p.inner_start {
            mid_starts[g_idx] = Some(mid_full.len() + (p.inner_start - cursor));
        }
        g_idx += 1;
    }
    mid_full.push_str(&input[cursor..target_end]);

    let eligible_count = mid_starts.iter().filter(|s| s.is_some()).count();
    if eligible_count == 0 {
        return false;
    }

    let tail_end = next_char_boundary(input, (target_end + 2).min(input.len()));
    let closer_tail = &input[target_end..tail_end];

    let mut try_accept = |i: usize, ms: usize| -> bool {
        let p = &group[i];
        let mid_slice = &mid_full[ms..];
        let mid_for_scan = format!("{mid_slice}{closer_tail}");
        let mut mid_edits = Vec::new();
        let next_pos = scan_paired_quote_span(
            &mid_for_scan,
            0,
            mid_slice.len(),
            q,
            2,
            p.reject_standalone,
            depth,
            &mut mid_edits,
        );

        if next_pos == mid_slice.len() + 2 {
            let final_slice = apply_edits(mid_slice, &mid_edits);
            let pre_end = edits[base_idx..split_idx].partition_point(|e| e.end <= p.open_pos);
            edits.truncate(base_idx + pre_end);
            emit_edit_if_changed(input, p.inner_start, target_end, &final_slice, edits);
            other_stack.retain(|o| o.open_pos < p.open_pos);
            *pos = (target_end + 2).min(input.len());
            return true;
        }

        if next_pos <= mid_slice.len() {
            let tail_len = mid_slice.len() - next_pos;
            if target_end >= p.inner_start + tail_len {
                let raw_resume_pos = target_end - tail_len;
                let tail_untouched = input[raw_resume_pos..target_end] == mid_slice[next_pos..]
                    && !edits[base_idx..split_idx]
                        .iter()
                        .any(|e| e.start < target_end && e.end > raw_resume_pos);
                if tail_untouched {
                    let final_prefix = apply_edits(&mid_slice[..next_pos], &mid_edits);
                    let pre_end =
                        edits[base_idx..split_idx].partition_point(|e| e.end <= p.open_pos);
                    edits.truncate(base_idx + pre_end);
                    emit_edit_if_changed(
                        input,
                        p.inner_start,
                        raw_resume_pos,
                        &final_prefix,
                        edits,
                    );
                    other_stack.retain(|o| o.open_pos < p.open_pos);
                    *pos = raw_resume_pos;
                    return true;
                }
            }
        }
        false
    };

    if eligible_count == 1 {
        if let Some((i, ms)) = mid_starts
            .iter()
            .enumerate()
            .find_map(|(i, s)| s.map(|ms| (i, ms)))
        {
            let mut mid_cache = BareLineCache::default();
            let mid_blocker = mid_cache.next_blocker(&mid_full, ms, q, mode, depth, mid_full.len());
            if mid_blocker > mid_full.len() {
                return try_accept(i, ms);
            }
        }
        return false;
    }

    // Multiple surviving openers (`K > 1`) sharing `(q, target_end)`: O(N) single unescape + memoized scan.
    let sub_mode = if q == b'"' {
        ScanMode::InsideJsonString
    } else {
        ScanMode::InsideSingleQuotedString
    };
    let (mid_unesc, span_map) = if q == b'"' {
        unescape_json_with_spans(&mid_full)
    } else {
        unescape_single_with_spans(&mid_full)
    };
    let mut unesc_cache = BareLineCache::default();
    let mut visited_memo = vec![0u8; mid_unesc.len() + 1];
    let mut prev_case_c = None;

    for (i, ms_opt) in mid_starts.iter().enumerate() {
        let Some(ms) = *ms_opt else {
            continue;
        };
        let u_start = map_raw_to_unesc(&span_map, ms);
        if is_unesc_unblocked_memoized(
            &mid_unesc,
            &span_map,
            u_start,
            sub_mode,
            depth + 1,
            &mut unesc_cache,
            &mut visited_memo,
            &mut prev_case_c,
        ) && try_accept(i, ms)
        {
            return true;
        }
    }
    false
}

fn flush_pending_bare(
    pending_dq: &mut Vec<PendingBare>,
    pending_sq: &mut Vec<PendingBare>,
    input: &str,
    mode: ScanMode,
    depth: usize,
    pos: &mut usize,
    edits: &mut Vec<TextEdit>,
) -> bool {
    let mut accepted = false;
    loop {
        let flush_dq = pending_dq.last().is_some_and(|p| *pos >= p.inner_end);
        let flush_sq = pending_sq.last().is_some_and(|p| *pos >= p.inner_end);
        match (flush_dq, flush_sq) {
            (false, false) => break,
            (true, false) => {
                accepted |=
                    reconcile_bare_group(pending_dq, pending_sq, input, mode, depth, pos, edits);
            }
            (false, true) => {
                accepted |=
                    reconcile_bare_group(pending_sq, pending_dq, input, mode, depth, pos, edits);
            }
            (true, true) => {
                if pending_dq.last().unwrap().inner_end <= pending_sq.last().unwrap().inner_end {
                    accepted |= reconcile_bare_group(
                        pending_dq, pending_sq, input, mode, depth, pos, edits,
                    );
                } else {
                    accepted |= reconcile_bare_group(
                        pending_sq, pending_dq, input, mode, depth, pos, edits,
                    );
                }
            }
        }
    }
    accepted
}

fn is_opp_quote_opener_in_span(input: &str, inner_start: usize, opp_pos: usize, opp_q: u8) -> bool {
    let qchar = char::from(opp_q);
    let mut opp_open = false;
    let mut backslashes = 0usize;
    for (rel, ch) in input[inner_start..=opp_pos].char_indices() {
        let abs = inner_start + rel;
        if ch == qchar && backslashes.is_multiple_of(2) {
            if opp_open {
                if abs == opp_pos {
                    return false;
                }
                opp_open = false;
            } else {
                let opens = opp_q == b'"' || is_single_quote_opener(input, abs, false);
                if abs == opp_pos {
                    return opens;
                }
                opp_open = opens;
            }
        }
        if ch == '\\' {
            backslashes += 1;
        } else {
            backslashes = 0;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn try_handle_opp_quote_crossing(
    input: &str,
    inner_start: usize,
    inner_end: usize,
    q: u8,
    mode: ScanMode,
    depth: usize,
    bare_cache: &mut BareLineCache,
    pending_dq: &mut Vec<PendingBare>,
    pending_sq: &mut Vec<PendingBare>,
    edits: &mut Vec<TextEdit>,
) -> Option<usize> {
    try_handle_opp_quote_crossing_impl(
        input,
        inner_start,
        inner_end,
        q,
        mode,
        depth,
        bare_cache,
        pending_dq,
        pending_sq,
        edits,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn try_handle_opp_quote_crossing_impl(
    input: &str,
    inner_start: usize,
    inner_end: usize,
    q: u8,
    mode: ScanMode,
    depth: usize,
    bare_cache: &mut BareLineCache,
    pending_dq: &mut Vec<PendingBare>,
    pending_sq: &mut Vec<PendingBare>,
    edits: &mut Vec<TextEdit>,
    opp_opener_confirmed: bool,
    saved_inner_edits_len: Option<usize>,
) -> Option<usize> {
    let allow_newlines = mode != ScanMode::TopLevel;
    let opp_q = if q == b'"' { b'\'' } else { b'"' };
    if inner_end <= inner_start || input.as_bytes()[inner_end - 1] != opp_q {
        return None;
    }
    let opp_pos = inner_end - 1;
    if !opp_opener_confirmed && !is_opp_quote_opener_in_span(input, inner_start, opp_pos, opp_q) {
        return None;
    }
    find_inline_secret_prefix_before_open_quote(input, inner_start, opp_pos)?;
    let mut opp_end_opt =
        bare_cache.find_closed_quote_cached(input, inner_end, opp_q, allow_newlines);
    if let Some(oe) = opp_end_opt
        && allow_newlines
        && should_reject_cross_newline_quote(input, inner_end, oe, opp_q, false, depth, false)
    {
        bare_cache.note_cross_newline_quote_reject(input, inner_end, oe, opp_q);
        opp_end_opt = None;
    }
    if let Some(oe) = opp_end_opt {
        if oe <= inner_end {
            return None;
        }
    } else if !has_payload_after_inner_end(input, inner_end, false) {
        return None;
    }

    let bytes = input.as_bytes();
    let is_stop_opp = |cursor: usize, c: char, backslashes: usize| {
        matches!(c, '\n' | '\r' | '}')
            || (mode == ScanMode::TopLevel
                && opp_q == b'\''
                && c == '"'
                && backslashes.is_multiple_of(2)
                && cursor > inner_end
                && bytes.get(cursor + 1).is_none_or(|&nb| {
                    nb.is_ascii_whitespace() || matches!(nb, b',' | b'}' | b']' | b';' | b'&')
                }))
    };

    let red = "[REDACTED]";
    let (later_end, opp_end_limit, red_raw_start, trunc_end, virtual_slice) =
        if let Some(opp_end) = opp_end_opt {
            let mut later_end =
                bare_cache.find_closed_quote_cached(input, opp_end + 1, q, allow_newlines);
            if let Some(le) = later_end
                && allow_newlines
                && should_reject_cross_newline_quote(input, inner_start, le, q, false, depth, false)
            {
                bare_cache.note_cross_newline_quote_reject(input, inner_start, le, q);
                later_end = None;
            }
            let trunc_end = if later_end.is_some() {
                0
            } else if allow_newlines {
                input.len()
            } else {
                input[opp_end + 1..]
                    .find(['\n', '\r'])
                    .map_or(input.len(), |r| opp_end + 1 + r)
            };
            let outer_end = later_end.unwrap_or(trunc_end);
            let removed_len = opp_end - (opp_pos + 1);
            let mut vs = String::with_capacity((outer_end - inner_start) - removed_len + red.len());
            vs.push_str(&input[inner_start..opp_pos + 1]);
            vs.push_str(red);
            vs.push_str(&input[opp_end..outer_end]);
            (later_end, opp_end, opp_pos + 1, trunc_end, vs)
        } else {
            let mut later_end =
                bare_cache.find_closed_quote_cached(input, inner_end + 1, q, allow_newlines);
            if let Some(le) = later_end
                && allow_newlines
                && should_reject_cross_newline_quote(input, inner_start, le, q, false, depth, false)
            {
                bare_cache.note_cross_newline_quote_reject(input, inner_start, le, q);
                later_end = None;
            }
            if let Some(le) = later_end {
                let mut vs = String::with_capacity((opp_pos + 1 - inner_start) + red.len());
                vs.push_str(&input[inner_start..opp_pos + 1]);
                vs.push_str(red);
                (Some(le), le, opp_pos + 1, 0, vs)
            } else {
                let trunc_end = find_truncation_end_skipping_redacted_until(
                    input,
                    inner_end + 1,
                    input.len(),
                    is_stop_opp,
                );
                let mut vs = String::with_capacity((opp_pos + 1 - inner_start) + red.len());
                vs.push_str(&input[inner_start..opp_pos + 1]);
                vs.push_str(red);
                (None, trunc_end, inner_end + 1, trunc_end, vs)
            }
        };

    let v_red_start = (opp_pos + 1) - inner_start;
    let v_red_end = v_red_start + red.len();
    let emit_opp_fallback = opp_end_opt.is_none();
    let preserve_outer_closer = red_raw_start > inner_end;

    let map_v_pos = |v: usize| -> usize {
        if v <= v_red_start {
            inner_start + v
        } else if v >= v_red_end {
            opp_end_limit + (v - v_red_end)
        } else {
            opp_pos + 1
        }
    };

    let emit_mapped_virtual_edits =
        |v_edits: Vec<TextEdit>,
         raw_resume_pos: usize,
         mark_unclosed: bool,
         out_edits: &mut Vec<TextEdit>| {
            let mut opp_emitted = false;
            let mut covered_opp = false;
            for e in v_edits {
                let rs = map_v_pos(e.start);
                let re = map_v_pos(e.end);
                if e.start <= v_red_start && e.end >= v_red_end {
                    covered_opp = true;
                }
                if !opp_emitted
                    && !covered_opp
                    && (emit_opp_fallback || raw_resume_pos > opp_end_limit)
                    && rs >= opp_end_limit
                {
                    let prev_len = out_edits.len();
                    emit_edit_if_changed(input, red_raw_start, opp_end_limit, red, out_edits);
                    if emit_opp_fallback {
                        mark_last_edit_unclosed(out_edits, prev_len);
                    }
                    opp_emitted = true;
                }
                if preserve_outer_closer && e.start <= v_red_start && e.end >= v_red_end {
                    if rs < inner_end && input[rs..inner_end] != e.replacement {
                        out_edits.push(TextEdit {
                            start: rs,
                            end: inner_end,
                            replacement: e.replacement,
                            preserve_trailing_sq_escape: e.preserve_trailing_sq_escape,
                            paired_dq_open: None,
                            from_unclosed_quote: mark_unclosed || e.from_unclosed_quote,
                        });
                    }
                    if re > red_raw_start {
                        let prev_len = out_edits.len();
                        emit_edit_if_changed(input, red_raw_start, re, red, out_edits);
                        if emit_opp_fallback || mark_unclosed || e.from_unclosed_quote {
                            mark_last_edit_unclosed(out_edits, prev_len);
                        }
                    }
                    opp_emitted = true;
                } else if re > rs && input[rs..re] != e.replacement {
                    out_edits.push(TextEdit {
                        start: rs,
                        end: re,
                        replacement: e.replacement,
                        preserve_trailing_sq_escape: e.preserve_trailing_sq_escape,
                        paired_dq_open: None,
                        from_unclosed_quote: mark_unclosed || e.from_unclosed_quote,
                    });
                }
            }
            if !opp_emitted && !covered_opp && (emit_opp_fallback || raw_resume_pos > opp_end_limit)
            {
                let prev_len = out_edits.len();
                emit_edit_if_changed(input, red_raw_start, opp_end_limit, red, out_edits);
                if emit_opp_fallback {
                    mark_last_edit_unclosed(out_edits, prev_len);
                }
            }
        };

    if let Some(le) = later_end {
        if let Some(saved_len) = saved_inner_edits_len {
            edits.truncate(saved_len);
        }
        let is_key_opener_le = starts_with_quoted_key_colon(input, le, q);
        let tail = &input[le..next_char_boundary(input, le + 1)];
        let virtual_for_scan = format!("{virtual_slice}{tail}");
        let mut v_edits = Vec::new();
        let v_next_pos = scan_paired_quote_span(
            &virtual_for_scan,
            0,
            virtual_slice.len(),
            q,
            1,
            is_key_opener_le,
            depth,
            &mut v_edits,
        );
        let raw_resume_pos = if v_next_pos > virtual_slice.len() {
            le + 1
        } else {
            map_v_pos(v_next_pos)
        };
        emit_mapped_virtual_edits(v_edits, raw_resume_pos, false, edits);
        return Some(raw_resume_pos);
    }

    if q == b'"' {
        if let Some(saved_len) = saved_inner_edits_len {
            edits.truncate(saved_len);
        }
        while let Some(e_min) = [pending_dq.last(), pending_sq.last()]
            .into_iter()
            .flatten()
            .map(|p| p.inner_end)
            .filter(|&e_min| e_min < trunc_end)
            .min()
        {
            if e_min > opp_pos && e_min <= opp_end_limit {
                while pending_dq.last().is_some_and(|p| p.inner_end == e_min) {
                    pending_dq.pop();
                }
                while pending_sq.last().is_some_and(|p| p.inner_end == e_min) {
                    pending_sq.pop();
                }
                continue;
            }
            let saved_edits_len = edits.len();
            if depth < MAX_REDACTION_DEPTH && e_min > inner_start {
                let v_e_min = if e_min <= opp_pos {
                    e_min - inner_start
                } else {
                    v_red_end + (e_min - opp_end_limit)
                };
                let raw_slice = &virtual_slice[..v_e_min];
                let (unesc, span_map) = unescape_json_with_spans(raw_slice);
                let sub_edits = redact_level(&unesc, ScanMode::InsideJsonString, depth + 1);
                let mut v_edits = Vec::new();
                push_mapped_edits(
                    raw_slice,
                    &unesc,
                    0,
                    &span_map,
                    sub_edits,
                    ScanMode::InsideJsonString,
                    false,
                    &mut v_edits,
                );
                emit_mapped_virtual_edits(v_edits, e_min, false, edits);
            } else if e_min > opp_end_limit {
                emit_edit_if_changed(input, red_raw_start, opp_end_limit, red, edits);
            }
            let mut probe_pos = e_min;
            if flush_pending_bare(
                pending_dq,
                pending_sq,
                input,
                mode,
                depth,
                &mut probe_pos,
                edits,
            ) {
                return Some(probe_pos);
            }
            edits.truncate(saved_edits_len);
        }
        if depth < MAX_REDACTION_DEPTH && !virtual_slice.is_empty() {
            let (unesc, span_map) = unescape_json_with_spans(&virtual_slice);
            let sub_edits = redact_level(&unesc, ScanMode::InsideJsonString, depth + 1);
            let mut v_edits = Vec::new();
            push_mapped_edits(
                &virtual_slice,
                &unesc,
                0,
                &span_map,
                sub_edits,
                ScanMode::InsideJsonString,
                false,
                &mut v_edits,
            );
            emit_mapped_virtual_edits(v_edits, trunc_end, true, edits);
        } else {
            emit_edit_if_changed(input, red_raw_start, opp_end_limit, red, edits);
        }
        return Some(trunc_end.max(inner_start));
    }

    if saved_inner_edits_len.is_some() {
        let prev_len = edits.len();
        emit_edit_if_changed(input, red_raw_start, opp_end_limit, red, edits);
        if emit_opp_fallback {
            mark_last_edit_unclosed(edits, prev_len);
        }
    } else {
        let v_edits = redact_level(&virtual_slice, mode, depth);
        emit_mapped_virtual_edits(v_edits, trunc_end, false, edits);
    }
    if opp_end_opt.is_none() && opp_q == b'"' && depth < MAX_REDACTION_DEPTH {
        let eol = if allow_newlines {
            input.len()
        } else {
            input[trunc_end..]
                .find(['\n', '\r'])
                .map_or(input.len(), |r| trunc_end + r)
        };
        if eol > trunc_end {
            let raw_slice = &input[trunc_end..eol];
            let (unesc, span_map) = unescape_json_with_spans(raw_slice);
            let sub_edits = redact_level(&unesc, ScanMode::InsideJsonString, depth + 1);
            let prev_len = edits.len();
            push_mapped_edits(
                raw_slice,
                &unesc,
                trunc_end,
                &span_map,
                sub_edits,
                ScanMode::InsideJsonString,
                false,
                edits,
            );
            mark_last_edit_unclosed(edits, prev_len);
            return Some(eol);
        }
    }
    Some(trunc_end.max(inner_start))
}

#[allow(clippy::too_many_arguments)]
fn scan_paired_quote_span(
    input: &str,
    inner_start: usize,
    inner_end: usize,
    q: u8,
    quote_len: usize,
    is_key_opener: bool,
    depth: usize,
    edits: &mut Vec<TextEdit>,
) -> usize {
    let sub_mode = if q == b'"' {
        ScanMode::InsideJsonString
    } else {
        ScanMode::InsideSingleQuotedString
    };
    let is_bare_escaped_sq = q == b'\'' && quote_len == 2;
    let prefix = if is_key_opener {
        Some(InlineQuotePrefix::SplitAt(inner_end))
    } else {
        find_inline_secret_prefix_before_open_quote(input, inner_start, inner_end)
    };
    match prefix {
        Some(InlineQuotePrefix::SplitAt(resume_pos)) => {
            if depth < MAX_REDACTION_DEPTH && resume_pos > inner_start {
                let raw_slice = &input[inner_start..resume_pos];
                let (unesc, span_map) = if q == b'"' {
                    unescape_json_with_spans(raw_slice)
                } else {
                    unescape_single_with_spans(raw_slice)
                };
                let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
                push_mapped_edits(
                    raw_slice,
                    &unesc,
                    inner_start,
                    &span_map,
                    sub_edits,
                    sub_mode,
                    is_bare_escaped_sq,
                    edits,
                );
            }
            resume_pos
        }
        Some(InlineQuotePrefix::BearerAfterApiKey(bearer_abs)) => {
            if depth < MAX_REDACTION_DEPTH && inner_end > inner_start {
                let raw_slice = &input[inner_start..inner_end];
                let (unesc, span_map) = if q == b'"' {
                    unescape_json_with_spans(raw_slice)
                } else {
                    unescape_single_with_spans(raw_slice)
                };
                let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
                let mut mapped = Vec::with_capacity(sub_edits.len());
                push_mapped_edits(
                    raw_slice,
                    &unesc,
                    inner_start,
                    &span_map,
                    sub_edits,
                    sub_mode,
                    is_bare_escaped_sq,
                    &mut mapped,
                );
                let covered = mapped
                    .iter()
                    .any(|e| e.start <= bearer_abs && e.end >= bearer_abs + 6);
                if covered {
                    edits.extend(mapped);
                    return inner_end + quote_len;
                }
                for e in mapped {
                    if e.end <= bearer_abs {
                        edits.push(e);
                    }
                }
            }
            bearer_abs
        }
        None => {
            if depth < MAX_REDACTION_DEPTH && inner_end > inner_start {
                let raw_slice = &input[inner_start..inner_end];
                let (unesc, span_map) = if q == b'"' {
                    unescape_json_with_spans(raw_slice)
                } else {
                    unescape_single_with_spans(raw_slice)
                };
                let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
                push_mapped_edits(
                    raw_slice,
                    &unesc,
                    inner_start,
                    &span_map,
                    sub_edits,
                    sub_mode,
                    is_bare_escaped_sq,
                    edits,
                );
            }
            inner_end + quote_len
        }
    }
}

fn has_non_empty_value_at(s: &str, pos: usize) -> bool {
    if pos >= s.len() {
        return false;
    }
    let bytes = s.as_bytes();
    let b = bytes[pos];
    if matches!(b, b'"' | b'\'') {
        let qchar = char::from(b);
        return s
            .get(pos + 1..)
            .and_then(|t| t.chars().next())
            .is_some_and(|c| {
                c != qchar && !c.is_whitespace() && !matches!(c, ',' | '}' | ']' | ')' | ';')
            });
    }
    let bs = bytes[pos..].iter().take_while(|&&x| x == b'\\').count();
    if !bs.is_multiple_of(2) && matches!(bytes.get(pos + bs), Some(b'"' | b'\'')) {
        let qchar = char::from(bytes[pos + bs]);
        return s
            .get(pos + bs + 1..)
            .and_then(|t| t.chars().next())
            .is_some_and(|c| {
                c != qchar && !c.is_whitespace() && !matches!(c, ',' | '}' | ']' | ')' | ';')
            });
    }
    s.get(pos..)
        .and_then(|t| t.chars().next())
        .is_some_and(|c| {
            !c.is_whitespace() && !matches!(c, ',' | ';' | '&' | '}' | ']' | '"' | '\'')
        })
}

fn strip_chained_auth_scheme(
    s: &str,
    mut cur: usize,
    allow_newlines: bool,
    allow_non_auth_headers: bool,
) -> usize {
    while let Some(next) = ["bearer", "basic", "token"].iter().find_map(|scheme| {
        if s.get(cur..cur + scheme.len())
            .is_some_and(|sub| sub.eq_ignore_ascii_case(scheme))
        {
            let next_ws = skip_inline_val_ws(s, cur + scheme.len(), allow_newlines);
            if next_ws > cur + scheme.len() {
                return Some(next_ws);
            }
        }
        None
    }) {
        cur = next;
    }
    let bytes = s.as_bytes();
    let mut probe = cur;
    let prefixes: &[&str] = if allow_non_auth_headers {
        &[
            "proxy-authorization:",
            "x-authorization:",
            "authorization:",
            "x-api-key:",
            "api-key:",
        ]
    } else {
        &["proxy-authorization:", "x-authorization:", "authorization:"]
    };
    loop {
        let mut matched_prefix = false;
        for &prefix in prefixes {
            if s.get(probe..probe + prefix.len())
                .is_some_and(|sub| sub.eq_ignore_ascii_case(prefix))
            {
                probe = skip_inline_val_ws(s, probe + prefix.len(), allow_newlines);
                matched_prefix = true;
                break;
            }
        }
        if !matched_prefix
            && let Some(field) = SENSITIVE_FIELDS.iter().find(|f| {
                (allow_non_auth_headers
                    || f.eq_ignore_ascii_case("authorization")
                    || f.eq_ignore_ascii_case("proxy-authorization")
                    || f.eq_ignore_ascii_case("x-authorization"))
                    && s.get(probe..probe + f.len())
                        .is_some_and(|sub| sub.eq_ignore_ascii_case(f))
                    && bytes.get(probe + f.len()) == Some(&b'=')
            })
        {
            let raw_val_start = probe + field.len() + 1;
            let ws_val = skip_json_ws(s, raw_val_start);
            probe = if ws_val > raw_val_start
                && is_quote_or_bare_escaped_quote_at(s, ws_val)
                && (allow_newlines || !s[raw_val_start..ws_val].contains(['\n', '\r']))
            {
                ws_val
            } else {
                raw_val_start
            };
            matched_prefix = true;
        }
        if !matched_prefix {
            break;
        }
        let mut stripped_scheme = false;
        while let Some(next) = ["bearer", "basic", "token"].iter().find_map(|scheme| {
            if s.get(probe..probe + scheme.len())
                .is_some_and(|sub| sub.eq_ignore_ascii_case(scheme))
            {
                let next_ws = skip_inline_val_ws(s, probe + scheme.len(), allow_newlines);
                if next_ws > probe + scheme.len() {
                    return Some(next_ws);
                }
            }
            None
        }) {
            probe = next;
            cur = probe;
            stripped_scheme = true;
        }
        if !stripped_scheme && has_non_empty_value_at(s, probe) {
            cur = probe;
        }
    }
    cur
}

fn match_inline_secret_value_start(
    s: &str,
    pos: usize,
    allow_newlines: bool,
) -> Option<(usize, bool)> {
    let bytes = s.as_bytes();
    let b = *bytes.get(pos)?;

    // 4b. `Authorization:` header (+ optional bearer/basic/token scheme or chained auth prefix)
    if matches!(b, b'a' | b'A')
        && s.get(pos..pos + 14)
            .is_some_and(|sub| sub.eq_ignore_ascii_case("authorization:"))
        && prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric() && c != '_')
    {
        let val_start = skip_inline_val_ws(s, pos + 14, allow_newlines);
        if val_start >= s.len() {
            return Some((val_start, false));
        }
        let tok_start = strip_chained_auth_scheme(s, val_start, allow_newlines, true);
        return Some((tok_start, false));
    }

    // 4c. `X-API-Key:` / `API-Key:` headers (disallowing leading `-`, so `my-api-key:` is untouched)
    if matches!(b, b'x' | b'X' | b'a' | b'A')
        && prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    {
        for hdr in ["x-api-key:", "api-key:"] {
            if s.get(pos..pos + hdr.len())
                .is_some_and(|sub| sub.eq_ignore_ascii_case(hdr))
            {
                let val_start = skip_inline_val_ws(s, pos + hdr.len(), allow_newlines);
                if val_start >= s.len() {
                    return Some((val_start, false));
                }
                let tok_start = strip_chained_auth_scheme(s, val_start, allow_newlines, true);
                return Some((tok_start, false));
            }
        }
    }

    // 4d. `Bearer <token>`
    if matches!(b, b'b' | b'B')
        && s.get(pos..pos + 6)
            .is_some_and(|sub| sub.eq_ignore_ascii_case("bearer"))
        && prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    {
        let mut tok_start = skip_inline_val_ws(s, pos + 6, allow_newlines);
        if tok_start > pos + 6 {
            while let Some(next) = ["bearer", "basic", "token"].iter().find_map(|scheme| {
                if s.get(tok_start..tok_start + scheme.len())
                    .is_some_and(|sub| sub.eq_ignore_ascii_case(scheme))
                {
                    let next_ws = skip_inline_val_ws(s, tok_start + scheme.len(), allow_newlines);
                    if next_ws > tok_start + scheme.len() {
                        return Some(next_ws);
                    }
                }
                None
            }) {
                tok_start = next;
            }
            return Some((tok_start, false));
        }
    }

    // 4e. `<sensitive_field>=<value>`
    if b.is_ascii_alphabetic()
        && prev_boundary_char(s, pos).is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
        && let Some(field) = SENSITIVE_FIELDS.iter().find(|f| {
            s.get(pos..pos + f.len())
                .is_some_and(|sub| sub.eq_ignore_ascii_case(f))
                && bytes.get(pos + f.len()) == Some(&b'=')
        })
    {
        let raw_val_start = pos + field.len() + 1;
        let ws_val = skip_json_ws(s, raw_val_start);
        let val_start = if ws_val > raw_val_start
            && is_quote_or_bare_escaped_quote_at(s, ws_val)
            && (allow_newlines || !s[raw_val_start..ws_val].contains(['\n', '\r']))
        {
            ws_val
        } else {
            raw_val_start
        };
        let tok_start = strip_chained_auth_scheme(s, val_start, allow_newlines, true);
        return Some((tok_start, true));
    }

    None
}

fn redact_level(input: &str, mode: ScanMode, depth: usize) -> Vec<TextEdit> {
    let mut edits = Vec::new();
    let bytes = input.as_bytes();
    let allow_newlines = mode != ScanMode::TopLevel;
    let mut pos = 0usize;
    let mut bare_cache = BareLineCache::default();
    let mut pending_dq: Vec<PendingBare> = Vec::new();
    let mut pending_sq: Vec<PendingBare> = Vec::new();
    let mut clamped_case_c: Option<(usize, usize, &'static str)> = None;

    loop {
        while pos < input.len() {
            let flush_accepted = flush_pending_bare(
                &mut pending_dq,
                &mut pending_sq,
                input,
                mode,
                depth,
                &mut pos,
                &mut edits,
            );
            if let Some((orig_tok_start, clamped_at, repl)) = clamped_case_c.take()
                && !flush_accepted
                && pos == clamped_at
                && pos < input.len()
            {
                let next_pl = [pending_dq.last(), pending_sq.last()]
                    .into_iter()
                    .flatten()
                    .map(|p| p.inner_end)
                    .filter(|&e| e > pos)
                    .min();
                let cont_limit = next_pl.unwrap_or(input.len());
                let after_pl = clamped_at + 2;
                if after_pl == cont_limit && next_pl == Some(after_pl) {
                    if edits.last().is_some_and(|e| {
                        e.start == orig_tok_start && e.end == clamped_at && e.replacement == repl
                    }) {
                        edits.last_mut().unwrap().end = after_pl;
                    } else {
                        emit_edit_preserving_sq_escape(
                            input,
                            orig_tok_start,
                            after_pl,
                            repl,
                            &mut edits,
                        );
                    }
                    clamped_case_c = Some((orig_tok_start, after_pl, repl));
                    pos = after_pl;
                    continue;
                }
                if after_pl < cont_limit {
                    let glue_after = input[after_pl..cont_limit].chars().next().is_some_and(|c| {
                        !c.is_whitespace()
                            && !matches!(c, ',' | ';' | '&' | '{' | '}' | ']' | '"' | '\'')
                            && !starts_with_bare_escaped_key_colon(input, after_pl)
                            && !starts_with_inline_secret_trigger(input, after_pl, mode)
                            && !input[after_pl..].starts_with("[REDACTED]")
                    });
                    if glue_after {
                        let cont_end =
                            find_unquoted_token_end_until(input, after_pl, cont_limit, mode);
                        if cont_end > after_pl {
                            if edits.last().is_some_and(|e| {
                                e.start == orig_tok_start
                                    && e.end == clamped_at
                                    && e.replacement == repl
                            }) {
                                edits.last_mut().unwrap().end = cont_end;
                            } else {
                                emit_edit_preserving_sq_escape(
                                    input,
                                    orig_tok_start,
                                    cont_end,
                                    repl,
                                    &mut edits,
                                );
                            }
                            if next_pl.is_some_and(|pl| pl < input.len() && cont_end == pl) {
                                clamped_case_c = Some((orig_tok_start, cont_end, repl));
                            }
                            pos = cont_end;
                            continue;
                        }
                    }
                }
            }
            if pos >= input.len() {
                break;
            }
            let b = bytes[pos];

            // 1. Backslash escapes & bare escaped-JSON fragments across all modes
            if b == b'\\' {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'\\' {
                    pos += 2;
                    continue;
                }
                if is_skipped_unicode_escape(bytes, pos, bytes.len(), mode) {
                    pos += 6;
                    continue;
                }
                if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'"' | b'\'') {
                    let q = bytes[pos + 1];
                    let inner_start = pos + 2;
                    if let Some((inner_end, reject_standalone)) =
                        bare_cache.next_strict_closer(input, inner_start, q, allow_newlines)
                    {
                        if let Some((colon_pos, key_unesc)) = find_colon_after_key(
                            input,
                            inner_end + 2,
                            &input[inner_start..inner_end],
                            q,
                        ) {
                            let val_start = skip_json_ws(input, colon_pos + 1);
                            let crossed_newline =
                                input[colon_pos + 1..val_start].contains(['\n', '\r']);
                            if is_sensitive_field(&key_unesc) {
                                if crossed_newline
                                    && (starts_with_quoted_key_colon(input, val_start, b'"')
                                        || starts_with_quoted_key_colon(input, val_start, b'\'')
                                        || starts_with_bare_escaped_key_colon(input, val_start))
                                {
                                    pos = val_start;
                                    continue;
                                }
                                let bs = bytes[val_start..]
                                    .iter()
                                    .take_while(|&&b| b == b'\\')
                                    .count();
                                if !bs.is_multiple_of(2)
                                    && matches!(bytes.get(val_start + bs), Some(b'"' | b'\''))
                                {
                                    pos = redact_sensitive_bare_escaped_value(
                                        input,
                                        val_start,
                                        bs,
                                        mode,
                                        depth,
                                        &mut bare_cache,
                                        &mut edits,
                                    );
                                    continue;
                                }
                                if matches!(bytes.get(val_start), Some(b'"' | b'\'')) {
                                    pos = redact_sensitive_quoted_value(
                                        input,
                                        val_start,
                                        mode,
                                        depth,
                                        &mut bare_cache,
                                        &mut edits,
                                    );
                                    continue;
                                }
                                pos = val_start;
                                continue;
                            }
                            // Non-sensitive bare escaped key: scan key inner text and, if value starts with `\"` or `\'`, scan it recursively
                            redact_non_sensitive_key_inner(
                                input,
                                inner_start,
                                inner_end,
                                q,
                                depth,
                                q == b'\'',
                                &mut edits,
                            );
                            if crossed_newline
                                && (starts_with_quoted_key_colon(input, val_start, b'"')
                                    || starts_with_quoted_key_colon(input, val_start, b'\'')
                                    || starts_with_bare_escaped_key_colon(input, val_start))
                            {
                                pos = val_start;
                                continue;
                            }
                            if bytes.get(val_start) == Some(&b'\\')
                                && matches!(bytes.get(val_start + 1), Some(b'"' | b'\''))
                            {
                                let q_val = bytes[val_start + 1];
                                let v_inner = val_start + 2;
                                if let Some((v_end, v_reject)) = bare_cache.next_strict_closer(
                                    input,
                                    v_inner,
                                    q_val,
                                    allow_newlines,
                                ) {
                                    let is_redacted_v_key_closer =
                                        &input[v_inner..v_end] == "[REDACTED]" && {
                                            let horiz = skip_horiz_ws(input, v_end + 2);
                                            bytes.get(horiz) == Some(&b':')
                                                || bytes.get(skip_json_ws(input, v_end + 2))
                                                    == Some(&b':')
                                        };
                                    pos = scan_paired_quote_span(
                                        input,
                                        v_inner,
                                        v_end,
                                        q_val,
                                        2,
                                        v_reject && !is_redacted_v_key_closer,
                                        depth,
                                        &mut edits,
                                    );
                                    continue;
                                }
                                let le = if allow_newlines {
                                    input.len()
                                } else {
                                    input[v_inner..]
                                        .find(['\n', '\r'])
                                        .map_or(input.len(), |r| v_inner + r)
                                };
                                if depth < MAX_REDACTION_DEPTH && le > v_inner {
                                    let sub_mode = if q_val == b'"' {
                                        ScanMode::InsideJsonString
                                    } else {
                                        ScanMode::InsideSingleQuotedString
                                    };
                                    let raw_slice = &input[v_inner..le];
                                    let (unesc, span_map) = if q_val == b'"' {
                                        unescape_json_with_spans(raw_slice)
                                    } else {
                                        unescape_single_with_spans(raw_slice)
                                    };
                                    let sub_edits = redact_level(&unesc, sub_mode, depth + 1);
                                    let prev_len = edits.len();
                                    push_mapped_edits(
                                        raw_slice,
                                        &unesc,
                                        v_inner,
                                        &span_map,
                                        sub_edits,
                                        sub_mode,
                                        q_val == b'\'',
                                        &mut edits,
                                    );
                                    mark_last_edit_unclosed(&mut edits, prev_len);
                                }
                                pos = le;
                                continue;
                            }
                            pos = colon_pos + 1;
                            continue;
                        }
                        // Standalone bare `\"...\"` or `\'...\'` without `:`: reject if blocked or opening key/secret
                        let blocker =
                            bare_cache.next_blocker(input, inner_start, q, mode, depth, inner_end);
                        if inner_end < blocker {
                            let is_redacted_key_closer =
                                &input[inner_start..inner_end] == "[REDACTED]" && {
                                    let horiz = skip_horiz_ws(input, inner_end + 2);
                                    bytes.get(horiz) == Some(&b':')
                                        || bytes.get(skip_json_ws(input, inner_end + 2))
                                            == Some(&b':')
                                };
                            pos = scan_paired_quote_span(
                                input,
                                inner_start,
                                inner_end,
                                q,
                                2,
                                reject_standalone && !is_redacted_key_closer,
                                depth,
                                &mut edits,
                            );
                            continue;
                        }
                        if depth < MAX_REDACTION_DEPTH {
                            let entry = PendingBare {
                                open_pos: pos,
                                inner_start,
                                inner_end,
                                q,
                                reject_standalone,
                                edits_start_idx: edits.len(),
                            };
                            if q == b'"' {
                                pending_dq.push(entry);
                            } else {
                                pending_sq.push(entry);
                            }
                        }
                    }
                    pos += 2;
                    continue;
                }
                pos += 1;
                continue;
            }

            // 2 & 3. Unified double-quoted `"..."` and single-quoted `'...'` strings/KV across all modes
            // (preserving prose apostrophes and `[REDACTED]'` boundaries)
            let just_redacted = edits
                .last()
                .is_some_and(|e| e.end == pos && e.replacement.ends_with("[REDACTED]"));
            if b == b'"' || (b == b'\'' && is_single_quote_opener(input, pos, just_redacted)) {
                let inner_start = pos + 1;
                let mut closed =
                    bare_cache.find_closed_quote_cached(input, inner_start, b, allow_newlines);
                let mut cross_nl_rejected = allow_newlines
                    && b == b'"'
                    && closed.is_none()
                    && bare_cache.is_cross_nl_rejected_dq(inner_start);
                if let Some(v_end) = closed
                    && allow_newlines
                    && should_reject_cross_newline_quote(
                        input,
                        inner_start,
                        v_end,
                        b,
                        false,
                        depth,
                        true,
                    )
                {
                    bare_cache.note_cross_newline_quote_reject(input, inner_start, v_end, b);
                    closed = None;
                    cross_nl_rejected = true;
                }
                if cross_nl_rejected {
                    pos += 1;
                    continue;
                }

                if let Some(inner_end) = closed {
                    if let Some((colon_pos, key_unesc)) = find_colon_after_key(
                        input,
                        inner_end + 1,
                        &input[inner_start..inner_end],
                        b,
                    ) {
                        let val_start = skip_json_ws(input, colon_pos + 1);
                        let crossed_newline =
                            input[colon_pos + 1..val_start].contains(['\n', '\r']);
                        if is_sensitive_field(&key_unesc) {
                            if crossed_newline
                                && (starts_with_quoted_key_colon(input, val_start, b'"')
                                    || starts_with_quoted_key_colon(input, val_start, b'\'')
                                    || starts_with_bare_escaped_key_colon(input, val_start))
                            {
                                pos = val_start;
                                continue;
                            }
                            if matches!(bytes.get(val_start), Some(b'"' | b'\'')) {
                                pos = redact_sensitive_quoted_value(
                                    input,
                                    val_start,
                                    mode,
                                    depth,
                                    &mut bare_cache,
                                    &mut edits,
                                );
                                continue;
                            }
                            let bs = bytes[val_start..]
                                .iter()
                                .take_while(|&&b| b == b'\\')
                                .count();
                            if !bs.is_multiple_of(2)
                                && matches!(bytes.get(val_start + bs), Some(b'"' | b'\''))
                            {
                                pos = redact_sensitive_bare_escaped_value(
                                    input,
                                    val_start,
                                    bs,
                                    mode,
                                    depth,
                                    &mut bare_cache,
                                    &mut edits,
                                );
                                continue;
                            }
                            pos = val_start;
                            continue;
                        }
                        redact_non_sensitive_key_inner(
                            input,
                            inner_start,
                            inner_end,
                            b,
                            depth,
                            false,
                            &mut edits,
                        );
                        if crossed_newline
                            && (starts_with_quoted_key_colon(input, val_start, b'"')
                                || starts_with_quoted_key_colon(input, val_start, b'\'')
                                || starts_with_bare_escaped_key_colon(input, val_start))
                        {
                            pos = val_start;
                            continue;
                        }
                        pos = colon_pos + 1;
                        continue;
                    }
                    let is_redacted_key_closer = &input[inner_start..inner_end] == "[REDACTED]"
                        && {
                            let horiz = skip_horiz_ws(input, inner_end + 1);
                            bytes.get(horiz) == Some(&b':')
                                || bytes.get(skip_json_ws(input, inner_end + 1)) == Some(&b':')
                        };
                    let is_key_opener = !is_redacted_key_closer
                        && starts_with_quoted_key_colon(input, inner_end, b);
                    if !is_key_opener
                        && let Some(next_pos) = try_handle_opp_quote_crossing(
                            input,
                            inner_start,
                            inner_end,
                            b,
                            mode,
                            depth,
                            &mut bare_cache,
                            &mut pending_dq,
                            &mut pending_sq,
                            &mut edits,
                        )
                    {
                        pos = next_pos;
                        continue;
                    }
                    let saved_edits_len = edits.len();
                    let next_pos = scan_paired_quote_span(
                        input,
                        inner_start,
                        inner_end,
                        b,
                        1,
                        is_key_opener,
                        depth,
                        &mut edits,
                    );
                    if !is_key_opener
                        && next_pos == inner_end + 1
                        && edits.len() > saved_edits_len
                        && inner_end > inner_start
                        && bytes[inner_end - 1] == if b == b'"' { b'\'' } else { b'"' }
                        && edits[saved_edits_len..].iter().all(|e| e.end < inner_end)
                        && find_inline_secret_prefix_before_open_quote(
                            input,
                            inner_start,
                            inner_end - 1,
                        )
                        .is_some()
                    {
                        let opp_q = if b == b'"' { b'\'' } else { b'"' };
                        let rel_edits: Vec<TextEdit> = edits[saved_edits_len..]
                            .iter()
                            .map(|e| TextEdit {
                                start: e.start - inner_start,
                                end: e.end - inner_start,
                                replacement: e.replacement.clone(),
                                preserve_trailing_sq_escape: e.preserve_trailing_sq_escape,
                                paired_dq_open: None,
                                from_unclosed_quote: e.from_unclosed_quote,
                            })
                            .collect();
                        let mid_inner = apply_edits(&input[inner_start..inner_end], &rel_edits);
                        if mid_inner.as_bytes().last() == Some(&opp_q)
                            && is_opp_quote_opener_in_span(
                                &mid_inner,
                                0,
                                mid_inner.len() - 1,
                                opp_q,
                            )
                            && let Some(opp_next) = try_handle_opp_quote_crossing_impl(
                                input,
                                inner_start,
                                inner_end,
                                b,
                                mode,
                                depth,
                                &mut bare_cache,
                                &mut pending_dq,
                                &mut pending_sq,
                                &mut edits,
                                true,
                                Some(saved_edits_len),
                            )
                        {
                            pos = opp_next;
                            continue;
                        }
                    }
                    pos = next_pos;
                    continue;
                }
                if b == b'"' {
                    // Truncated `"` with no closing `"` (on current line at TopLevel or when cross-NL rejected, else to EOF)
                    let mut trunc_end = if allow_newlines && !cross_nl_rejected {
                        input.len()
                    } else {
                        input[inner_start..]
                            .find(['\n', '\r'])
                            .map_or(input.len(), |r| inner_start + r)
                    };
                    if (just_redacted
                        || input[..pos]
                            .trim_end_matches([' ', '\t'])
                            .ends_with("[REDACTED]"))
                        && let Some(after_red) =
                            input[inner_start..trunc_end].strip_prefix("[REDACTED]")
                        && after_red
                            .chars()
                            .next()
                            .is_some_and(|c| matches!(c, '\n' | '\r' | '}'))
                    {
                        trunc_end = inner_start + "[REDACTED]".len();
                    }
                    let mut handled_by_pending = false;
                    while let Some(e_min) = [pending_dq.last(), pending_sq.last()]
                        .into_iter()
                        .flatten()
                        .map(|p| p.inner_end)
                        .filter(|&e_min| e_min < trunc_end)
                        .min()
                    {
                        let saved_edits_len = edits.len();
                        if depth < MAX_REDACTION_DEPTH && e_min > inner_start {
                            let raw_slice = &input[inner_start..e_min];
                            let (unesc, span_map) = unescape_json_with_spans(raw_slice);
                            let sub_edits =
                                redact_level(&unesc, ScanMode::InsideJsonString, depth + 1);
                            push_mapped_edits(
                                raw_slice,
                                &unesc,
                                inner_start,
                                &span_map,
                                sub_edits,
                                ScanMode::InsideJsonString,
                                false,
                                &mut edits,
                            );
                        }
                        let mut probe_pos = e_min;
                        if flush_pending_bare(
                            &mut pending_dq,
                            &mut pending_sq,
                            input,
                            mode,
                            depth,
                            &mut probe_pos,
                            &mut edits,
                        ) {
                            pos = probe_pos;
                            handled_by_pending = true;
                            break;
                        }
                        edits.truncate(saved_edits_len);
                    }
                    if handled_by_pending {
                        continue;
                    }
                    if depth < MAX_REDACTION_DEPTH && trunc_end > inner_start {
                        let raw_slice = &input[inner_start..trunc_end];
                        let (unesc, span_map) = unescape_json_with_spans(raw_slice);
                        let sub_edits = redact_level(&unesc, ScanMode::InsideJsonString, depth + 1);
                        let prev_len = edits.len();
                        push_mapped_edits(
                            raw_slice,
                            &unesc,
                            inner_start,
                            &span_map,
                            sub_edits,
                            ScanMode::InsideJsonString,
                            false,
                            &mut edits,
                        );
                        mark_last_edit_unclosed(&mut edits, prev_len);
                    }
                    pos = trunc_end.max(inner_start);
                    continue;
                }
                pos += 1;
                continue;
            }

            // 4. Inline Security Constructs
            // 4a. `v1.<seg1>.<seg2>.<seg3>` encrypted envelope
            if b == b'v' && {
                let pending_limit = [pending_dq.last(), pending_sq.last()]
                    .into_iter()
                    .flatten()
                    .map(|p| p.inner_end)
                    .filter(|&e| e > pos)
                    .min();
                if let Some((next_pos, hit_pending_limit)) =
                    scan_v1_envelope(input, pos, mode, pending_limit, &mut edits)
                {
                    if hit_pending_limit {
                        clamped_case_c = Some((pos, next_pos, "v1.[REDACTED]"));
                    }
                    pos = next_pos;
                    true
                } else {
                    false
                }
            } {
                continue;
            }

            // 4b–4e. `Authorization:`, `X-API-Key:`/`API-Key:`, `Bearer `, `<sensitive_field>=`
            if let Some((tok_start, quoted_kv_delims)) =
                match_inline_secret_value_start(input, pos, allow_newlines)
            {
                let pending_limit = [pending_dq.last(), pending_sq.last()]
                    .into_iter()
                    .flatten()
                    .map(|p| p.inner_end)
                    .filter(|&e| e > pos)
                    .min();
                let (next_pos, _, hit_pending_limit) = redact_token_at_span(
                    input,
                    tok_start,
                    mode,
                    quoted_kv_delims,
                    depth,
                    None,
                    pending_limit,
                    &mut bare_cache,
                    Some(&mut edits),
                );
                if hit_pending_limit {
                    clamped_case_c = Some((tok_start, next_pos, "[REDACTED]"));
                }
                pos = next_pos;
                continue;
            }

            // 5. Advance past current ASCII identifier `[A-Za-z0-9_]+` or 1 UTF-8 char
            if b.is_ascii_alphanumeric() || b == b'_' {
                pos += 1;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
            } else {
                pos = next_char_boundary(input, pos);
            }
        }

        flush_pending_bare(
            &mut pending_dq,
            &mut pending_sq,
            input,
            mode,
            depth,
            &mut pos,
            &mut edits,
        );
        if pos >= input.len() {
            break;
        }
    }

    edits
}

/// Redacts credentials, bearer tokens, and `v1.` encrypted envelopes from log/error strings.
pub fn redact_sensitive_text(input: &str) -> String {
    let edits = redact_level(input, ScanMode::TopLevel, 0);
    apply_edits(input, &edits)
}

#[derive(Clone)]
struct ZeroizingKey([u8; 32]);

impl Drop for ZeroizingKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone)]
struct VaultEntry {
    scope: ScopeKey,
    key_id: String,
    envelope: String,
    revoked: bool,
}

#[derive(Default)]
struct VaultState {
    active_key_id: String,
    keys: BTreeMap<String, ZeroizingKey>,
    entries: BTreeMap<String, VaultEntry>,
    managed_apps: BTreeMap<(ProductCode, TargetProviderSlug), ManagedAppCredentials>,
    seq: u64,
}

/// Local tenant- and cell-scoped AES-256-GCM secret vault (`v1.` envelopes) with key rotation.
pub struct LocalAesSecretVault {
    state: RwLock<VaultState>,
}

impl LocalAesSecretVault {
    pub fn new(initial_key_id: impl Into<String>, initial_key: [u8; 32]) -> Self {
        let key_id = initial_key_id.into();
        let mut keys = BTreeMap::new();
        keys.insert(key_id.clone(), ZeroizingKey(initial_key));
        Self {
            state: RwLock::new(VaultState {
                active_key_id: key_id,
                keys,
                entries: BTreeMap::new(),
                managed_apps: BTreeMap::new(),
                seq: 0,
            }),
        }
    }

    pub fn from_passphrase(key_id: impl Into<String>, passphrase: &str) -> Self {
        let hash = Sha256::digest(passphrase.as_bytes());
        let mut key = [0u8; 32];
        key.copy_from_slice(&hash);
        Self::new(key_id, key)
    }

    /// Registers a new active master key while keeping prior keys available for decryption & re-encryption.
    pub fn rotate_master_key(&self, new_key_id: impl Into<String>, new_key: [u8; 32]) {
        let mut guard = self.state.write().expect("vault lock");
        let id = new_key_id.into();
        guard.keys.insert(id.clone(), ZeroizingKey(new_key));
        guard.active_key_id = id;
    }

    pub fn register_managed_app(
        &self,
        product_code: ProductCode,
        provider: TargetProviderSlug,
        creds: ManagedAppCredentials,
    ) {
        let mut guard = self.state.write().expect("vault lock");
        guard.managed_apps.insert((product_code, provider), creds);
    }

    pub fn inspect_raw_envelope(&self, reference: &SecretReference) -> Option<String> {
        let guard = self.state.read().expect("vault lock");
        guard
            .entries
            .get(reference.as_str())
            .map(|e| e.envelope.clone())
    }

    pub fn entry_key_id(&self, reference: &SecretReference) -> Option<String> {
        let guard = self.state.read().expect("vault lock");
        guard
            .entries
            .get(reference.as_str())
            .map(|e| e.key_id.clone())
    }

    fn scope_aad(scope: &ScopeKey) -> Vec<u8> {
        format!(
            "product:{}:cell:{}:tenant:{}",
            scope.product_code.as_str(),
            scope.cell_id.as_str(),
            scope.tenant_id.as_str()
        )
        .into_bytes()
    }
}

impl HostSecretPort for LocalAesSecretVault {
    fn put_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        owner_id: &'a str,
        purpose: &'a str,
        plaintext_json: &'a [u8],
    ) -> BoxFuture<'a, Result<SecretReference, IntegrationError>> {
        Box::pin(async move {
            let mut guard = self.state.write().expect("vault lock");
            let active_key_id = guard.active_key_id.clone();
            let key = guard
                .keys
                .get(&active_key_id)
                .ok_or_else(|| {
                    IntegrationError::service_unavailable(
                        "SECRET_KEY_MISSING",
                        "Active vault key missing",
                        RequestId::try_new("req_vault").expect("literal"),
                    )
                })?
                .0;
            let aad = Self::scope_aad(scope);
            let envelope = encrypt_v1_envelope(&key, &aad, plaintext_json).map_err(|e| {
                e.into_integration_error(RequestId::try_new("req_vault").expect("literal"))
            })?;

            guard.seq += 1;
            let ref_str = format!(
                "cell:{}:tenant:{}:{}:{}:{}",
                scope.cell_id.as_str(),
                scope.tenant_id.as_str(),
                purpose,
                owner_id,
                guard.seq
            );
            guard.entries.insert(
                ref_str.clone(),
                VaultEntry {
                    scope: scope.clone(),
                    key_id: active_key_id,
                    envelope,
                    revoked: false,
                },
            );
            SecretReference::try_new(ref_str)
        })
    }

    fn get_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
    ) -> BoxFuture<'a, Result<Vec<u8>, IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_vault").expect("literal");
            let guard = self.state.read().expect("vault lock");
            let entry = guard.entries.get(reference.as_str()).ok_or_else(|| {
                IntegrationError::not_found(
                    "SECRET_NOT_FOUND",
                    "Secret reference not found",
                    req_id.clone(),
                )
            })?;
            if entry.scope != *scope {
                return Err(IntegrationError::forbidden(
                    "SECRET_SCOPE_MISMATCH",
                    "Secret belongs to another tenant or cell",
                    req_id,
                ));
            }
            if entry.revoked {
                return Err(IntegrationError::forbidden(
                    "SECRET_REVOKED",
                    "Secret reference has been revoked",
                    req_id,
                ));
            }
            let aad = Self::scope_aad(scope);
            if let Some(primary) = guard.keys.get(&entry.key_id)
                && let Ok(plain) = decrypt_v1_envelope(&primary.0, &aad, &entry.envelope)
            {
                return Ok(plain);
            }
            for key in guard.keys.values() {
                if let Ok(plain) = decrypt_v1_envelope(&key.0, &aad, &entry.envelope) {
                    return Ok(plain);
                }
            }
            Err(IntegrationError::forbidden(
                "SECRET_DECRYPT_FAILED",
                "Unable to decrypt secret envelope",
                req_id,
            ))
        })
    }

    fn rotate_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
        new_plaintext_json: &'a [u8],
    ) -> BoxFuture<'a, Result<SecretReference, IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_vault").expect("literal");
            let mut guard = self.state.write().expect("vault lock");
            let existing = guard.entries.get(reference.as_str()).ok_or_else(|| {
                IntegrationError::not_found(
                    "SECRET_NOT_FOUND",
                    "Secret reference not found",
                    req_id.clone(),
                )
            })?;
            if existing.scope != *scope {
                return Err(IntegrationError::forbidden(
                    "SECRET_SCOPE_MISMATCH",
                    "Secret belongs to another tenant or cell",
                    req_id,
                ));
            }
            if existing.revoked {
                return Err(IntegrationError::forbidden(
                    "SECRET_REVOKED",
                    "Cannot rotate a revoked secret",
                    req_id,
                ));
            }

            let active_key_id = guard.active_key_id.clone();
            let key = guard
                .keys
                .get(&active_key_id)
                .ok_or_else(|| {
                    IntegrationError::service_unavailable(
                        "SECRET_KEY_MISSING",
                        "Active vault key missing",
                        req_id.clone(),
                    )
                })?
                .0;
            let aad = Self::scope_aad(scope);
            let envelope = encrypt_v1_envelope(&key, &aad, new_plaintext_json)
                .map_err(|e| e.into_integration_error(req_id))?;

            guard.seq += 1;
            let new_ref = format!("{}:rot{}", reference.as_str(), guard.seq);
            if let Some(old) = guard.entries.get_mut(reference.as_str()) {
                old.revoked = true;
            }
            guard.entries.insert(
                new_ref.clone(),
                VaultEntry {
                    scope: scope.clone(),
                    key_id: active_key_id,
                    envelope,
                    revoked: false,
                },
            );
            SecretReference::try_new(new_ref)
        })
    }

    fn revoke_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        reference: &'a SecretReference,
    ) -> BoxFuture<'a, Result<(), IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_vault").expect("literal");
            let mut guard = self.state.write().expect("vault lock");
            let entry = guard.entries.get_mut(reference.as_str()).ok_or_else(|| {
                IntegrationError::not_found(
                    "SECRET_NOT_FOUND",
                    "Secret reference not found",
                    req_id.clone(),
                )
            })?;
            if entry.scope != *scope {
                return Err(IntegrationError::forbidden(
                    "SECRET_SCOPE_MISMATCH",
                    "Secret belongs to another tenant or cell",
                    req_id,
                ));
            }
            entry.revoked = true;
            entry.envelope.zeroize();
            Ok(())
        })
    }

    fn resolve_managed_app_secret<'a>(
        &'a self,
        scope: &'a ScopeKey,
        provider: TargetProviderSlug,
    ) -> BoxFuture<'a, Result<ManagedAppCredentials, IntegrationError>> {
        Box::pin(async move {
            let req_id = RequestId::try_new("req_vault").expect("literal");
            let guard = self.state.read().expect("vault lock");
            guard
                .managed_apps
                .get(&(scope.product_code, provider))
                .cloned()
                .ok_or_else(|| {
                    IntegrationError::unprocessable_entity(
                        "MANAGED_APP_NOT_CONFIGURED",
                        format!(
                            "Managed app credentials not configured for {} on {}",
                            provider, scope.product_code
                        ),
                        req_id,
                    )
                })
        })
    }
}
