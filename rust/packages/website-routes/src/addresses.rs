use super::*;
use regex::Regex;
use std::{fmt::Write, sync::LazyLock};
use url::{Url, form_urlencoded};

static SEGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[\p{L}\p{N}][\p{L}\p{N}_-]*\z").unwrap());

/// Normalize raw editorial path segments exactly once. Escaped input,
/// traversal, reserved filenames and ambiguous separators are rejected.
pub fn website_path(input: &str) -> Result<String> {
    if length(input) > 1024
        || input
            .bytes()
            .any(|c| c <= 32 || matches!(c, 127 | b'%' | b'\\' | b'?' | b'#'))
    {
        return Err(issue(
            "invalid_path",
            "Paths cannot contain encoding, whitespace, query strings, fragments, or backslashes.",
        ));
    }
    let normalized = icu_normalizer::ComposingNormalizer::new_nfc()
        .normalize(input)
        .to_lowercase();
    let mut output = String::from("/");
    for part in normalized.split('/').filter(|s| !s.is_empty()) {
        if !SEGMENT.is_match(part)
            || matches!(part, "con" | "prn" | "aux" | "nul" | "com1" | "lpt1")
        {
            return Err(issue(
                "invalid_path",
                "Use safe path segments without traversal or reserved filenames.",
            ));
        }
        for c in part.bytes() {
            // Only letters, numbers, underscore and hyphen remain.
            if c.is_ascii() {
                output.push(char::from(c))
            } else {
                write!(&mut output, "%{c:02X}").unwrap()
            }
        }
        output.push('/');
    }
    Ok(output)
}

fn protected(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "auth" | "key" | "sig")
        || name.starts_with("x-amz-")
        || [
            "token",
            "secret",
            "signature",
            "credential",
            "authorization",
            "password",
            "api-key",
            "api_key",
            "apikey",
        ]
        .iter()
        .any(|word| name.contains(word))
}

pub(super) fn root(url: &Url) -> bool {
    url.path() == "/"
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty)
}
pub(super) fn external(value: &Value, contact: bool) -> Result<Url> {
    parse(
        value
            .as_str()
            .ok_or_else(|| issue("invalid_url", "A public absolute URL is required."))?,
        contact,
    )
}
fn parse(value: &str, contact: bool) -> Result<Url> {
    if length(value) > 2048 || value.bytes().any(|b| b <= 32 || b == b'\\') {
        return Err(issue("invalid_url", "A public absolute URL is required."));
    }
    let url = Url::parse(value)
        .map_err(|_| issue("invalid_url", "A public absolute URL is required."))?;
    let linked = matches!(url.scheme(), "http" | "https") || contact && url.scheme() == "mailto";
    let sensitive_fragment = url.fragment().is_some_and(|s| {
        s.contains('=') && form_urlencoded::parse(s.as_bytes()).any(|(k, _)| protected(&k))
    });
    if !linked
        || !url.username().is_empty()
        || url.password().is_some()
        || sensitive_fragment
        || url.query_pairs().any(|(k, _)| protected(&k))
    {
        return Err(issue(
            "invalid_url",
            "URL scheme, credentials, or signed query parameters are not permitted.",
        ));
    }
    Ok(url)
}

/// Validate a link for display. This function does not authorize the
/// server to fetch a URL. Contact links may also use the mailto scheme.
pub fn website_external_url(value: &str, contact: bool) -> Result<String> {
    Ok(parse(value, contact)?.to_string())
}
