//! Link candidates for private announcement previews and unsent drafts.
//!
//! Callers must establish current read authority first and prove that
//! sources belong to one tenant, Creator and cell. Supply only the public
//! fields needed below. This module never contacts a provider or returns
//! a source object. It cannot authorize sending an announcement.
pub mod bunny;
use serde_json::Value;
use std::fmt::Write;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidLink,
    WrongBinding,
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").expect("write to string");
        }
    }
    out
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub platform: String,
    pub url: String,
}

fn candidate(platform: &str, url: &str, native: bool) -> Option<Link> {
    if platform.is_empty() || url.contains(['\r', '\n']) || url.encode_utf16().count() > 500 {
        return None;
    }
    if (native && url.starts_with("/creators/"))
        || Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "https" | "http")
                && u.username().is_empty()
                && u.password().is_none()
        })
    {
        Some(Link {
            platform: platform.to_owned(),
            url: url.to_owned(),
        })
    } else {
        None
    }
}

/// Only the host's configured origin and accepted native destination
/// identifiers may be used. A label and a browser URL do not grant a
/// right to publish. Validate durability again when rendering a template.
pub struct Site<'a> {
    pub origin: &'a str,
    pub creator_slug: &'a str,
    pub native: &'a [String],
    pub collection_provider: &'a str,
}

impl Site<'_> {
    fn permalink(&self, kind: &str, slug: &str) -> Option<String> {
        if self.creator_slug.is_empty() || slug.is_empty() {
            return None;
        }
        Some(format!(
            "{}/creators/{}/{kind}/{}",
            self.origin.strip_suffix('/').unwrap_or(self.origin),
            encode(self.creator_slug),
            encode(slug)
        ))
    }

    /// After optional unsigned playback, consider the newest live
    /// publication first. Ties preserve the host's input order.
    pub fn work<'a>(
        &self,
        work: &Value,
        playback: Option<&str>,
        rows: impl IntoIterator<Item = &'a Value>,
    ) -> Option<Link> {
        if let Some(link) = playback.and_then(|url| candidate("bunny", url, false)) {
            return Some(link);
        }
        let id = text(&work["workId"])?;
        let mut current: Vec<_> = rows
            .into_iter()
            .filter(|p| p["workId"] == id && p["status"] == "live")
            .collect();
        current.sort_by(|a, b| text(&b["updatedAt"]).cmp(&text(&a["updatedAt"])));
        current.into_iter().find_map(|p| {
            let platform = text(&p["destination"])?;
            let local = self.native.iter().any(|v| v == platform);
            let public = match text(&p["remoteUrl"]) {
                Some(url) => url.to_owned(),
                None if local => self.permalink("works", text(&work["slug"])?)?,
                _ => return None,
            };
            candidate(platform, &public, local)
        })
    }

    /// Only non-private, published collections have a native permalink.
    pub fn collection(&self, collection: &Value) -> Option<Link> {
        if collection["status"] != "published" || collection["visibility"] == "private" {
            return None;
        }
        candidate(
            self.collection_provider,
            &self.permalink("collections", text(&collection["slug"])?)?,
            self.native.iter().any(|v| v == self.collection_provider),
        )
    }
}

/// Last fallback for a Work. Supply only authorized accounts and
/// the current Work's canonical asset IDs, in host lookup order.
pub fn external(work: &str, assets: &[&str], accounts: &[&str], rows: &[&Value]) -> Option<Link> {
    if work.is_empty() {
        return None;
    }
    accounts
        .iter()
        .filter(|a| !a.is_empty())
        .find_map(|account| {
            rows.iter().find_map(|p| {
                let asset = text(&p["assetId"])?;
                if p["externalAccountId"] != *account
                    || p["syncStatus"] != "active"
                    || (asset != work && !assets.contains(&asset))
                {
                    return None;
                }
                candidate(text(&p["platform"])?, text(&p["externalUrl"])?, false)
            })
        })
}

/// Prefer a bound collection ID. A legacy delivery lacking this field
/// must have the exact title and complete nonempty Work selection.
pub fn delivery<'a>(
    creator: &str,
    id: &str,
    title: &str,
    works: &[String],
    rows: impl IntoIterator<Item = &'a Value>,
) -> Option<Link> {
    if id.is_empty() || creator.is_empty() {
        return None;
    }
    let mut rows: Vec<_> = rows
        .into_iter()
        .filter(|r| r["creatorIdentityId"] == creator)
        .collect();
    rows.sort_by(|a, b| text(&b["updatedAt"]).cmp(&text(&a["updatedAt"])));
    rows.into_iter().take(10_000).find_map(|r| {
        if r["status"] != "sent" {
            return None;
        }
        let p = &r["discordPublication"];
        let bound = if let Some(source) = text(&p["sourceCollectionId"]) {
            source == id
        } else {
            p["mode"] == "collection"
                && !title.is_empty()
                && p["title"] == title
                && !works.is_empty()
                && p["works"].as_array().is_some_and(|w| {
                    w.len() == works.len()
                        && w.iter()
                            .all(|v| works.iter().any(|work| v["workId"] == *work))
                })
        };
        if !bound {
            return None;
        }
        candidate("discord", text(&r["remoteUrl"])?, false)
    })
}

#[cfg(test)]
mod tests;
