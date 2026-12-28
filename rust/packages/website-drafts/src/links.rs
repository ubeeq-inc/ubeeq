use super::*;
use regex::Regex;
use std::sync::LazyLock;
use url::{Url, form_urlencoded};

static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u:token|secret|signature|credential|authorization|password|api[-_]?key|^auth$|^key$|^sig$|^x-amz-)").unwrap()
});
static HOST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[a-f0-9:]+\])$").unwrap());

/// Match the public website link contract. Links are checked syntactically
/// only. They never authorize a network request on the editor's behalf.
pub(super) fn external(value: &Value, contact: bool) -> Result<Url> {
    let raw = string(value)?;
    if raw.encode_utf16().count() > 2048 || raw.chars().any(|c| c <= ' ' || c == '\\') {
        return Err(Error::InvalidUrl);
    }
    let url = Url::parse(raw).map_err(|_| Error::InvalidUrl)?;
    if !(matches!(url.scheme(), "http" | "https") || contact && url.scheme() == "mailto")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query_pairs().any(|(key, _)| SENSITIVE.is_match(&key))
        || url.fragment().filter(|s| s.contains('=')).is_some_and(|s| {
            form_urlencoded::parse(s.as_bytes()).any(|(key, _)| SENSITIVE.is_match(&key))
        })
    {
        return Err(Error::InvalidUrl);
    }
    Ok(url)
}

fn root(url: &Url) -> bool {
    url.path() == "/"
        && url.query().unwrap_or_default().is_empty()
        && url.fragment().unwrap_or_default().is_empty()
}

pub(super) fn validate(site: &Value) -> Result<()> {
    if let Some(value) = site.get("publicBaseUrl").filter(|s| *s != "") {
        check(root(&external(value, false)?))?;
    }
    for link in list(site, "navigationLinks")?
        .iter()
        .chain(list(site, "footerLinks")?)
    {
        text(&link["label"])?;
        external(&link["url"], true)?;
    }
    let Some(config) = site.get("embedding") else {
        return Ok(());
    };
    if let Some(v) = config.get("responsive") {
        check(v.is_boolean())?;
    }
    one_of(&config["mode"], &["disabled", "selected", "any"])?;
    one_of(&config["presentation"], &["full", "content"])?;
    check((200..=2000).contains(&number(&config["height"])?))?;
    if config["mode"] != "disabled" {
        check(
            rows(&site["pages"])?
                .iter()
                .any(|page| page["state"] == "ready" && page["id"] == config["pageId"]),
        )?;
    }
    let entries = rows(&config["origins"])?;
    check(entries.len() <= 10 && (!entries.is_empty() || config["mode"] != "selected"))?;
    let mut origins = BTreeSet::new();
    for value in entries {
        let raw = string(value)?;
        check(
            !raw.chars()
                .any(|c| c.is_whitespace() || ";,*'\"<>".contains(c)),
        )?;
        let origin = Url::parse(raw).map_err(|_| Error::InvalidUrl)?;
        check(
            matches!(origin.scheme(), "http" | "https")
                && root(&origin)
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.host_str().is_some_and(|h| HOST.is_match(h)),
        )?;
        origins.insert(origin.origin().ascii_serialization());
    }
    check(origins.iter().map(String::len).sum::<usize>() + origins.len().saturating_sub(1) <= 650)?;
    for key in ["parentUrl", "sourceUrl"] {
        if let Some(value) = config.get(key).filter(|s| *s != "") {
            let url = external(value, false)?;
            check(url.scheme() == "https" && url.fragment().unwrap_or_default().is_empty())?;
            if key == "sourceUrl" {
                check(url.query().unwrap_or_default().is_empty() && url.path().ends_with('/'))?;
            } else if config["mode"] == "selected" {
                check(
                    entries
                        .iter()
                        .any(|v| *v == url.origin().ascii_serialization()),
                )?;
            }
        }
    }
    Ok(())
}
