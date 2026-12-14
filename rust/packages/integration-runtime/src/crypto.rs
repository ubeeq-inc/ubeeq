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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnclosingQuote {
    None,
    Double,
    EscapedDouble,
    Single,
    EscapedSingle,
}

fn enclosing_quote_at(s: &str, pos: usize) -> EnclosingQuote {
    let line_start = s[..pos].rfind(['\n', '\r']).map(|i| i + 1).unwrap_or(0);
    let mut in_double = false;
    let mut in_escaped_double = false;
    let mut in_single = false;
    let mut in_escaped_single = false;
    let mut backslashes = 0usize;

    for ch in s[line_start..pos].chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        let even_bs = backslashes.is_multiple_of(2);
        backslashes = 0;

        if ch == '"' {
            if even_bs {
                if in_double {
                    in_double = false;
                    in_escaped_double = false;
                } else if !in_escaped_double && !in_escaped_single {
                    in_double = true;
                }
            } else if !in_escaped_single {
                in_escaped_double = !in_escaped_double;
            }
        } else if ch == '\'' && !in_double && !in_escaped_double {
            if even_bs {
                if in_single {
                    in_single = false;
                    in_escaped_single = false;
                } else if !in_escaped_single {
                    in_single = true;
                }
            } else {
                in_escaped_single = !in_escaped_single;
            }
        }
    }

    if in_escaped_double {
        EnclosingQuote::EscapedDouble
    } else if in_double {
        EnclosingQuote::Double
    } else if in_escaped_single {
        EnclosingQuote::EscapedSingle
    } else if in_single {
        EnclosingQuote::Single
    } else {
        EnclosingQuote::None
    }
}

fn find_unquoted_token_end<F>(
    s: &str,
    start: usize,
    quote_ctx: EnclosingQuote,
    is_other_stop: F,
) -> usize
where
    F: Fn(char) -> bool,
{
    let mut cursor = start;
    let mut backslashes = 0usize;
    while cursor < s.len() {
        if s[cursor..].starts_with("[REDACTED]") {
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
        let even_bs = backslashes.is_multiple_of(2);
        if ch == '"' {
            if even_bs {
                return cursor;
            }
            if quote_ctx == EnclosingQuote::Double {
                backslashes = 0;
                cursor += 1;
                continue;
            }
            return cursor - 1;
        }
        if ch == '\'' {
            if even_bs {
                return cursor;
            }
            if quote_ctx == EnclosingQuote::Single {
                backslashes = 0;
                cursor += 1;
                continue;
            }
            return cursor - 1;
        }
        if is_other_stop(ch) {
            return cursor;
        }
        backslashes = 0;
        cursor += ch.len_utf8();
    }
    s.len()
}

fn find_truncation_end_skipping_redacted<F>(s: &str, start: usize, is_stop: F) -> usize
where
    F: Fn(char) -> bool,
{
    let mut cursor = start;
    while cursor < s.len() {
        if s[cursor..].starts_with("[REDACTED]") {
            cursor += "[REDACTED]".len();
            continue;
        }
        let ch = s[cursor..].chars().next().unwrap();
        if is_stop(ch) {
            return cursor;
        }
        cursor += ch.len_utf8();
    }
    s.len()
}

/// Redacts a single token starting at `tok_start` (must be a char boundary).
/// Handles `"SECRET"`, `'SECRET'`, `\"SECRET\"`, `\'SECRET\'`, and unquoted tokens.
/// Preserves empty quotes (`""`, `''`), closing quotes of enclosing strings (`"missing Bearer ", ...`),
/// and existing `[REDACTED]` markers. Returns the next byte index to continue scanning from.
fn redact_token_at(out: &mut String, tok_start: usize, quoted_kv_delims: bool) -> usize {
    if tok_start >= out.len() {
        return out.len();
    }
    let bytes = out.as_bytes();
    let q = bytes[tok_start];

    // Case 1: Escaped quotes (`\"...\"` or `\'...\'`)
    if q == b'\\' && tok_start + 1 < bytes.len() && matches!(bytes[tok_start + 1], b'"' | b'\'') {
        let quote = bytes[tok_start + 1];
        let inner_start = tok_start + 2;
        if inner_start < out.len() {
            let first = out[inner_start..].chars().next().unwrap();
            if !first.is_whitespace()
                && !matches!(first, ',' | '}' | ']' | ')' | ';')
                && first != char::from(quote)
            {
                // Find closing `\<quote>` on the same line (odd preceding backslashes)
                let qchar = char::from(quote);
                let mut backslashes = 0usize;
                let mut closing: Option<usize> = None;
                for (rel, ch) in out[inner_start..].char_indices() {
                    if ch == '\n' || ch == '\r' {
                        break;
                    }
                    if ch == qchar && !backslashes.is_multiple_of(2) {
                        closing = Some(inner_start + rel - 1);
                        break;
                    }
                    if ch == '\\' {
                        backslashes += 1;
                    } else {
                        backslashes = 0;
                    }
                }
                if let Some(inner_end) = closing {
                    if inner_end > inner_start && &out[inner_start..inner_end] != "[REDACTED]" {
                        out.replace_range(inner_start..inner_end, "[REDACTED]");
                        return inner_start + "[REDACTED]".len() + 2;
                    }
                    return inner_end + 2;
                }
                // Truncated escaped-quoted token without closing quote
                let is_stop = |c: char| {
                    matches!(c, '\n' | '\r' | '}')
                        || c == qchar
                        || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
                };
                if out[inner_start..].starts_with("[REDACTED]")
                    && out[inner_start + "[REDACTED]".len()..]
                        .chars()
                        .next()
                        .is_none_or(is_stop)
                {
                    return inner_start + "[REDACTED]".len();
                }
                let end = find_truncation_end_skipping_redacted(out, inner_start, is_stop);
                if end > inner_start && &out[inner_start..end] != "[REDACTED]" {
                    out.replace_range(inner_start..end, "[REDACTED]");
                    return inner_start + "[REDACTED]".len();
                }
                return end.max(next_char_boundary(out, inner_start));
            }
        }
        return inner_start;
    }

    // Case 2: Unescaped quotes (`"..."` or `'...'`)
    if matches!(q, b'"' | b'\'') {
        let inner_start = tok_start + 1;
        if inner_start >= out.len() {
            return out.len();
        }
        let first = out[inner_start..].chars().next().unwrap();
        // Empty quotes `""`/`''` or closing quote of enclosing JSON/prose (`"Bearer ",` / `"Bearer "}`)
        if first == char::from(q)
            || first.is_whitespace()
            || matches!(first, ',' | '}' | ']' | ')' | ';')
        {
            return if first == char::from(q) {
                inner_start + 1
            } else {
                inner_start
            };
        }
        // Find closing quote on same line (handling escaped quotes inside)
        let mut backslashes = 0usize;
        let mut closing: Option<usize> = None;
        for (rel, ch) in out[inner_start..].char_indices() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            if ch == char::from(q) && backslashes.is_multiple_of(2) {
                closing = Some(inner_start + rel);
                break;
            }
            if ch == '\\' {
                backslashes += 1;
            } else {
                backslashes = 0;
            }
        }
        if let Some(inner_end) = closing {
            if inner_end > inner_start && &out[inner_start..inner_end] != "[REDACTED]" {
                out.replace_range(inner_start..inner_end, "[REDACTED]");
                return inner_start + "[REDACTED]".len() + 1;
            }
            return inner_end + 1;
        }
        // Truncated quoted token without closing quote
        let is_stop = |c: char| {
            matches!(c, '\n' | '\r' | '}')
                || (q == b'\'' && c == '"')
                || (quoted_kv_delims && matches!(c, ',' | ';' | '&'))
        };
        if out[inner_start..].starts_with("[REDACTED]")
            && out[inner_start + "[REDACTED]".len()..]
                .chars()
                .next()
                .is_none_or(is_stop)
        {
            return inner_start + "[REDACTED]".len();
        }
        let end = find_truncation_end_skipping_redacted(out, inner_start, is_stop);
        if end > inner_start && &out[inner_start..end] != "[REDACTED]" {
            out.replace_range(inner_start..end, "[REDACTED]");
            return inner_start + "[REDACTED]".len();
        }
        return end.max(next_char_boundary(out, inner_start));
    }

    // Case 3: Unquoted token
    let quote_ctx = enclosing_quote_at(out, tok_start);
    let tok_end = find_unquoted_token_end(out, tok_start, quote_ctx, |c| {
        c.is_whitespace() || matches!(c, ',' | ';' | '&' | '}' | ']')
    });
    if tok_end > tok_start && &out[tok_start..tok_end] != "[REDACTED]" {
        out.replace_range(tok_start..tok_end, "[REDACTED]");
        tok_start + "[REDACTED]".len()
    } else {
        tok_end.max(next_char_boundary(out, tok_start))
    }
}

fn find_ascii_ci_kv_key(haystack: &str, from: usize, pat: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let p = pat.as_bytes();
    if p.is_empty() || from + p.len() > h.len() {
        return None;
    }
    (from..=h.len() - p.len()).find(|&i| {
        h[i..i + p.len()].eq_ignore_ascii_case(p)
            && haystack[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_')
    })
}

/// Redacts credentials, bearer tokens, and `v1.` encrypted envelopes from log/error strings.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = input.to_string();

    // Pass 1: Redact Bearer tokens across the entire string (case-insensitive, quoted/unquoted, UTF-8 safe)
    let mut search_from = 0usize;
    while search_from + 7 <= out.len() {
        let bytes = out.as_bytes();
        let found = (search_from..=bytes.len() - 7).find(|&i| {
            (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
                && bytes[i + 6].is_ascii_whitespace()
        });
        let Some(pos) = found else {
            break;
        };
        let mut tok_start = pos + 6;
        while tok_start < bytes.len() && bytes[tok_start].is_ascii_whitespace() {
            tok_start += 1;
        }
        if tok_start >= out.len() {
            break;
        }
        search_from = redact_token_at(&mut out, tok_start, false);
    }

    // Pass 2: Redact Authorization: <scheme?> <credential> headers (case-insensitive)
    search_from = 0;
    while search_from + 14 <= out.len() {
        let bytes = out.as_bytes();
        let found = (search_from..=bytes.len() - 14).find(|&i| {
            (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && bytes[i..i + 14].eq_ignore_ascii_case(b"authorization:")
        });
        let Some(pos) = found else {
            break;
        };
        let mut val_start = pos + 14;
        while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
            val_start += 1;
        }
        if val_start >= out.len() {
            break;
        }
        let mut tok_start = val_start;
        for scheme in [
            b"bearer".as_slice(),
            b"basic".as_slice(),
            b"token".as_slice(),
        ] {
            if tok_start + scheme.len() < bytes.len()
                && bytes[tok_start..tok_start + scheme.len()].eq_ignore_ascii_case(scheme)
                && bytes[tok_start + scheme.len()].is_ascii_whitespace()
            {
                tok_start += scheme.len();
                while tok_start < bytes.len() && bytes[tok_start].is_ascii_whitespace() {
                    tok_start += 1;
                }
                break;
            }
        }
        if tok_start >= out.len() {
            break;
        }
        search_from = redact_token_at(&mut out, tok_start, false);
    }

    // Pass 2b: Redact explicit X-API-Key: / API-Key: headers (case-insensitive)
    for hdr in [b"x-api-key:".as_slice(), b"api-key:".as_slice()] {
        search_from = 0;
        while search_from + hdr.len() <= out.len() {
            let bytes = out.as_bytes();
            let found = (search_from..=bytes.len() - hdr.len()).find(|&i| {
                (i == 0
                    || (!bytes[i - 1].is_ascii_alphanumeric()
                        && bytes[i - 1] != b'_'
                        && bytes[i - 1] != b'-'))
                    && bytes[i..i + hdr.len()].eq_ignore_ascii_case(hdr)
            });
            let Some(pos) = found else {
                break;
            };
            let mut val_start = pos + hdr.len();
            while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
                val_start += 1;
            }
            if val_start >= out.len() {
                break;
            }
            search_from = redact_token_at(&mut out, val_start, false);
        }
    }

    // Pass 3: Redact v1.<iv>.<tag>.<ct> envelopes
    search_from = 0;
    while let Some(rel) = out[search_from..].find("v1.") {
        let start = search_from + rel;
        let quote_ctx = enclosing_quote_at(&out, start);
        let end = find_unquoted_token_end(&out, start, quote_ctx, |c| {
            c.is_whitespace() || matches!(c, ',' | '}')
        });
        let candidate = &out[start..end];
        if candidate.split('.').count() == 4 {
            out.replace_range(start..end, "v1.[REDACTED]");
            search_from = start + "v1.[REDACTED]".len();
        } else {
            search_from = start + 3;
        }
    }

    // Pass 4: Redact key=value and JSON "key":"value" forms for sensitive field names (case-insensitive)
    for field in [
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
    ] {
        out = redact_field_occurrences(&out, field);
    }

    out
}

fn redact_field_occurrences(input: &str, field: &str) -> String {
    let mut result = input.to_string();

    // Form 1: field=value, field="value", field='value' (case-insensitive on field)
    let eq_pat = format!("{field}=");
    let mut idx = 0usize;
    while let Some(pos) = find_ascii_ci_kv_key(&result, idx, &eq_pat) {
        let val_start = pos + eq_pat.len();
        idx = redact_token_at(&mut result, val_start, true);
    }

    // Form 2: "field":"value", "field": "value", \"field\":\"value\" (case-insensitive on field)
    let f_bytes = field.as_bytes();
    idx = 0;
    while idx + f_bytes.len() + 2 <= result.len() {
        let bytes = result.as_bytes();
        let Some(pos) = (idx..=bytes.len() - f_bytes.len()).find(|&i| {
            i >= 1
                && bytes[i - 1] == b'"'
                && bytes[i..i + f_bytes.len()].eq_ignore_ascii_case(f_bytes)
        }) else {
            break;
        };
        let mut preceding_backslashes = 0usize;
        let mut bs_idx = pos - 1;
        while bs_idx > 0 && bytes[bs_idx - 1] == b'\\' {
            preceding_backslashes += 1;
            bs_idx -= 1;
        }
        let escaped_key = !preceding_backslashes.is_multiple_of(2);
        let after_key = pos + f_bytes.len();
        let mut cursor = if escaped_key {
            if after_key + 1 < bytes.len()
                && bytes[after_key] == b'\\'
                && bytes[after_key + 1] == b'"'
            {
                after_key + 2
            } else {
                idx = after_key;
                continue;
            }
        } else if after_key < bytes.len() && bytes[after_key] == b'"' {
            after_key + 1
        } else {
            idx = after_key;
            continue;
        };

        while cursor < result.len() && result.as_bytes()[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= result.len() || result.as_bytes()[cursor] != b':' {
            idx = cursor;
            continue;
        }
        cursor += 1;
        while cursor < result.len() && result.as_bytes()[cursor].is_ascii_whitespace() {
            cursor += 1;
        }

        if escaped_key {
            if result[cursor..].starts_with("\\\"") {
                let val_start = cursor + 2;
                let mut backslashes = 0usize;
                let mut val_end = None;
                for (rel, ch) in result[val_start..].char_indices() {
                    if ch == '\n' || ch == '\r' {
                        break;
                    }
                    if ch == '"' && !backslashes.is_multiple_of(2) {
                        val_end = Some(val_start + rel - 1);
                        break;
                    }
                    if ch == '\\' {
                        backslashes += 1;
                    } else {
                        backslashes = 0;
                    }
                }
                if let Some(end) = val_end {
                    if end > val_start && &result[val_start..end] != "[REDACTED]" {
                        result.replace_range(val_start..end, "[REDACTED]");
                        idx = val_start + "[REDACTED]".len() + 2;
                    } else {
                        idx = end + 2;
                    }
                } else {
                    let is_stop = |c: char| matches!(c, '\n' | '\r' | '"' | '}');
                    if result[val_start..].starts_with("[REDACTED]")
                        && result[val_start + "[REDACTED]".len()..]
                            .chars()
                            .next()
                            .is_none_or(is_stop)
                    {
                        idx = val_start + "[REDACTED]".len();
                    } else {
                        let end =
                            find_truncation_end_skipping_redacted(&result, val_start, is_stop);
                        if end > val_start && &result[val_start..end] != "[REDACTED]" {
                            result.replace_range(val_start..end, "[REDACTED]");
                            idx = val_start + "[REDACTED]".len();
                        } else {
                            idx = end.max(next_char_boundary(&result, val_start));
                        }
                    }
                }
            } else {
                idx = cursor;
            }
        } else if cursor < result.len() && result.as_bytes()[cursor] == b'"' {
            let val_start = cursor + 1;
            let mut backslashes = 0usize;
            let mut val_end = None;
            for (rel, ch) in result[val_start..].char_indices() {
                if ch == '\n' || ch == '\r' {
                    break;
                }
                if ch == '"' && backslashes.is_multiple_of(2) {
                    val_end = Some(val_start + rel);
                    break;
                }
                if ch == '\\' {
                    backslashes += 1;
                } else {
                    backslashes = 0;
                }
            }
            if let Some(end) = val_end {
                if end > val_start && &result[val_start..end] != "[REDACTED]" {
                    result.replace_range(val_start..end, "[REDACTED]");
                    idx = val_start + "[REDACTED]".len() + 1;
                } else {
                    idx = end + 1;
                }
            } else {
                let is_stop = |c: char| matches!(c, '\n' | '\r' | '}');
                if result[val_start..].starts_with("[REDACTED]")
                    && result[val_start + "[REDACTED]".len()..]
                        .chars()
                        .next()
                        .is_none_or(is_stop)
                {
                    idx = val_start + "[REDACTED]".len();
                } else {
                    let end = find_truncation_end_skipping_redacted(&result, val_start, is_stop);
                    if end > val_start && &result[val_start..end] != "[REDACTED]" {
                        result.replace_range(val_start..end, "[REDACTED]");
                        idx = val_start + "[REDACTED]".len();
                    } else {
                        idx = end.max(next_char_boundary(&result, val_start));
                    }
                }
            }
        } else {
            idx = cursor;
        }
    }

    result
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
