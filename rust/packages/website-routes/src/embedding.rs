use super::*;
use url::Url;

fn origin(raw: &Value) -> Result<String> {
    let value = raw
        .as_str()
        .filter(|v| {
            !v.chars()
                .any(|c| space(c) || matches!(c, ';' | ',' | '*' | '\'' | '"' | '<' | '>'))
        })
        .ok_or_else(|| {
            issue(
                "invalid_embedding",
                "Use complete origins such as https://www.example.com.",
            )
        })?;
    let url = Url::parse(value).map_err(|_| {
        issue(
            "invalid_embedding",
            "Use complete origins such as https://www.example.com.",
        )
    })?;
    let allowed = url.host_str().is_some_and(|host| {
        if host.starts_with('[') && host.ends_with(']') {
            return host[1..host.len() - 1]
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b':');
        }
        host.as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && host
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    });
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || !addresses::root(&url)
        || !allowed
    {
        return Err(issue(
            "invalid_embedding",
            "Enter origins without paths, credentials, query strings or fragments.",
        ));
    }
    Ok(url.origin().ascii_serialization())
}
/// Return distinct canonical origins suitable for a frame-ancestors policy.
pub fn website_embedding_origins(origins: &Value) -> Result<Vec<String>> {
    let rows = origins
        .as_array()
        .filter(|a| a.len() <= 10)
        .ok_or_else(|| {
            issue(
                "invalid_embedding",
                "Choose up to 10 exact embedding origins.",
            )
        })?;
    let mut normalized = rows.iter().map(origin).collect::<Result<Vec<_>>>()?;
    normalized.sort_unstable();
    normalized.dedup();
    if normalized.join(" ").len() > 650 {
        return Err(issue(
            "invalid_embedding",
            "The combined allowed origins must be at most 650 characters.",
        ));
    }
    Ok(normalized)
}

pub fn website_frame_ancestors(config: &Value) -> Result<String> {
    if !truthy(config) {
        return Ok("'none'".into());
    }
    match config["mode"].as_str() {
        Some("disabled") => Ok("'none'".into()),
        Some("any") => Ok("*".into()),
        Some("selected") => {
            let set = website_embedding_origins(&config["origins"])?;
            if set.is_empty() {
                return Err(issue(
                    "invalid_embedding",
                    "Add at least one allowed embedding origin.",
                ));
            }
            Ok(set.join(" "))
        }
        _ => Err(issue(
            "invalid_embedding",
            "Choose an embedding access option.",
        )),
    }
}

pub(super) fn validate(site: &Value) -> Result<()> {
    let config = &site["embedding"];
    if !truthy(config) {
        return Ok(());
    }
    if config.get("responsive").is_some_and(|v| !v.is_boolean()) {
        return Err(issue(
            "invalid_embedding",
            "Responsive embedding must be on or off.",
        ));
    }
    let mut parent = None;
    for key in ["parentUrl", "sourceUrl"] {
        let Some(value) = config.get(key) else {
            continue;
        };
        if !short(value, 2048) {
            return Err(issue("invalid_embedding", "Enter a valid embedding URL."));
        }
        if value == "" {
            continue;
        }
        let url = addresses::external(value, false)?;
        if url.scheme() != "https" || url.fragment().is_some_and(|s| !s.is_empty()) {
            return Err(issue(
                "invalid_embedding",
                "Embedding associations require public HTTPS URLs without credentials or fragments.",
            ));
        }
        if key == "sourceUrl" {
            if url.query().is_some_and(|s| !s.is_empty()) || !url.path().ends_with('/') {
                return Err(issue(
                    "invalid_embedding",
                    "Use a source website base URL ending in a slash.",
                ));
            }
        } else {
            parent = Some(url.origin().ascii_serialization())
        }
    }
    let mode = config["mode"].as_str();
    if let Some(parent) = parent
        && mode == Some("selected")
        && !config["origins"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|v| v == &parent))
    {
        return Err(issue(
            "invalid_embedding",
            "Add the parent website origin to allowed embedding origins.",
        ));
    }
    if !matches!(mode, Some("disabled" | "any" | "selected"))
        || !matches!(config["presentation"].as_str(), Some("full" | "content"))
        || !config["height"]
            .as_f64()
            .is_some_and(|h| h.fract() == 0.0 && (200.0..=2000.0).contains(&h))
        || mode != Some("disabled")
            && !site["pages"].as_array().is_some_and(|pages| {
                pages
                    .iter()
                    .any(|p| p["id"] == config["pageId"] && p["state"] == "ready")
            })
    {
        return Err(issue(
            "invalid_embedding",
            "Choose a Ready starting page, presentation and height between 200 and 2000 pixels.",
        ));
    }
    website_embedding_origins(&config["origins"])?;
    website_frame_ancestors(config)?;
    Ok(())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Generate the same lazy, escaped iframe and optional full-site link as
/// the editor for a validated page and a published website directory.
pub fn website_embed_code(site: &Value, public_url: &str) -> Result<String> {
    let routes = website_routes(site)?;
    let config = &site["embedding"];
    if !truthy(config) || config["mode"] == "disabled" {
        return Err(issue(
            "embedding_disabled",
            "Enable embedding and save settings first.",
        ));
    }
    let base = Url::parse(&website_external_url(public_url, false)?).map_err(|_| {
        issue(
            "invalid_url",
            "Use the published website URL ending in a slash.",
        )
    })?;
    if base.query().is_some_and(|s| !s.is_empty())
        || base.fragment().is_some_and(|s| !s.is_empty())
        || !base.path().ends_with('/')
    {
        return Err(issue(
            "invalid_url",
            "Use the published website URL ending in a slash.",
        ));
    }
    let path = config["pageId"]
        .as_str()
        .and_then(|id| routes.get(id))
        .ok_or_else(|| issue("missing_page", "Choose an available starting page."))?;
    let src = base.join(&format!("embed{path}")).map_err(|_| {
        issue(
            "invalid_url",
            "Use the published website URL ending in a slash.",
        )
    })?;
    let title = escape(site["title"].as_str().ok_or_else(|| {
        issue(
            "invalid_website",
            "Website identity, revision, title and locale are required.",
        )
    })?);
    let height = config["height"].as_f64().ok_or_else(|| {
        issue(
            "invalid_embedding",
            "Choose a Ready starting page, presentation and height between 200 and 2000 pixels.",
        )
    })? as u16;
    let responsive = config["responsive"] == true;
    let size = if responsive {
        ";height:80vh;min-height:320px"
    } else {
        ""
    };
    let mut html = format!(
        r#"<iframe src="{}" title="{title}" width="100%" height="{height}" style="border:0;max-width:100%{size}" loading="lazy" referrerpolicy="strict-origin-when-cross-origin"></iframe>"#,
        escape(src.as_str())
    );
    if responsive {
        let url = base.join(path.trim_start_matches('/')).map_err(|_| {
            issue(
                "invalid_url",
                "Use the published website URL ending in a slash.",
            )
        })?;
        html.push_str(&format!(
            r#"<p><a href="{}" target="_blank" rel="noopener noreferrer">Open full site</a></p>"#,
            escape(url.as_str())
        ));
    }
    Ok(html)
}
