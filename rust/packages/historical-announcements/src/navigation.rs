//! Validation is a fixed-point test. If the public URL normalizer
//! would change a single character, the link cannot be retained as sent.
use super::within;
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::sync::LazyLock;
use url::{Url, form_urlencoded};

static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^(?:access[_-]?token|refresh[_-]?token|token|authorization|auth|password|passwd|secret|client[_-]?secret|api[_-]?key|key|signature|sig|policy|key-pair-id|session(?:id|[_-]id)?|oauth.*|x-amz-.*|x-goog-.*|jwt|credential|code)$"
).expect("fixed key pattern")
});
static FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i-u)(?:access[_-]?token|refresh[_-]?token|token|secret|authorization|password|signature|session)="
).expect("fixed fragment pattern")
});

pub(super) fn space(c: char) -> bool {
    c == '\u{feff}' || c != '\u{85}' && c.is_whitespace()
}

pub(super) fn parameter(host: &str, key: &str, value: &str) -> bool {
    if !within(key, 200) || !within(value, 8192) {
        return false;
    }
    let mut name = key;
    while name
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("amp;"))
    {
        name = &name[4..];
    }
    !PRIVATE_KEY.is_match(&name.to_ascii_lowercase())
        && !((host.ends_with("discordapp.com") || host.ends_with("discordapp.net"))
            && matches!(name, "ex" | "is" | "hm"))
}

pub(super) fn media(value: &str) -> bool {
    Url::parse(value).is_ok_and(|v| {
        v.scheme() == "https"
            && v.username().is_empty()
            && v.password().is_none()
            && v.query().is_none_or(str::is_empty)
            && v.fragment().is_none_or(str::is_empty)
    })
}

pub(super) fn public(value: &str) -> bool {
    at_depth(value, 0)
}

fn at_depth(value: &str, depth: u8) -> bool {
    if depth > 4 || !within(value, 16384) {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.as_str() != value || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.scheme() {
        "http" | "https" => (),
        "mailto"
            if url.path().contains('@')
                && !value.to_ascii_lowercase().contains("%0a")
                && !value.to_ascii_lowercase().contains("%0d") => {}
        "tel" => {
            let digits = url.path().strip_prefix('+').unwrap_or(url.path());
            if digits.is_empty()
                || !digits
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"(). -".contains(&b))
            {
                return false;
            }
        }
        _ => return false,
    }
    let mut nested = false;
    for (k, v) in url.query_pairs() {
        if !parameter(url.host_str().unwrap_or_default(), &k, &v) {
            return false;
        }
        if v.get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            || v.get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        {
            // Setting a nested link drops duplicate keys and canonicalizes
            // the whole query using URLSearchParams.
            if !at_depth(&v, depth + 1)
                || url
                    .query_pairs()
                    .filter(|(name, _)| name == &k)
                    .take(2)
                    .count()
                    != 1
            {
                return false;
            }
            nested = true;
        }
    }
    if nested
        && form_urlencoded::Serializer::new(String::new())
            .extend_pairs(url.query_pairs())
            .finish()
            != url.query().unwrap_or_default()
    {
        return false;
    }
    if let Some(fragment) = url.fragment() {
        // A malformed escape makes decodeURIComponent reject the link.
        let bytes = fragment.as_bytes();
        if bytes.iter().enumerate().any(|(i, b)| {
            *b == b'%'
                && !bytes
                    .get(i + 1..i + 3)
                    .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
        }) {
            return false;
        }
        let Ok(decoded) = percent_decode_str(fragment).decode_utf8() else {
            return false;
        };
        if FRAGMENT.is_match(&decoded) {
            return false;
        }
    }
    true
}
