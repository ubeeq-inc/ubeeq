//! Visitor links are separate from authenticated API addresses. Never return
//! an untrusted response URL to a client or use one to select an API host.
use super::{identifier, trimmed};
use percent_encoding::percent_decode_str;
use serde_json::Value;
use url::Url;

fn numeric(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

/// The account's gallery index. This is not evidence of a particular folder.
pub fn gallery_index(username: &str) -> Option<Url> {
    if !identifier(username) {
        return None;
    }
    Url::parse(&format!("https://www.deviantart.com/{username}/gallery")).ok()
}

fn page_number(raw: &str, username: &str, folder: &str) -> Option<String> {
    if raw.encode_utf16().count() > 1000 {
        return None;
    }
    let url = Url::parse(trimmed(raw)).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(
            url.host_str(),
            Some("deviantart.com" | "www.deviantart.com")
        )
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let mut parts = url.path_segments()?.filter(|part| !part.is_empty());
    let owner = percent_decode_str(parts.next()?).decode_utf8().ok()?;
    if !owner.eq_ignore_ascii_case(username) || parts.next()? != "gallery" {
        return None;
    }
    let page = parts.next()?;
    if !numeric(page) || (numeric(folder) && folder != page) || parts.count() > 1 {
        return None;
    }
    Some(page.to_owned())
}

/// Resolve a visitor URL from a verified folder and its public metadata.
/// Only supply a previous link for the same account and folder. A numeric
/// ID can identify the page directly. A UUID alone cannot.
pub fn public_url(
    username: &str,
    folder: &str,
    metadata: &Value,
    previous: Option<&str>,
) -> Option<Url> {
    if !identifier(folder) {
        return None;
    }
    let mut url = gallery_index(username)?;
    let page = [
        metadata["url"].as_str(),
        metadata["public_url"].as_str(),
        metadata["html_url"].as_str(),
        previous,
    ]
    .into_iter()
    .flatten()
    .find_map(|value| page_number(value, username, folder))
    .or_else(|| numeric(folder).then(|| folder.to_owned()))?;
    url.path_segments_mut().ok()?.push(&page);
    Some(url)
}
