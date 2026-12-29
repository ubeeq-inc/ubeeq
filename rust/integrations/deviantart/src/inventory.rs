//! Private gallery inventory reads. Hosts authenticate the account, enforce
//! the response byte limit before parsing and recheck the grant on each page.
use serde_json::Value;
use url::Url;

const LIMIT: usize = 24;
const MAX_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Identity,
    Page,
    Cursor,
    Budget,
}

#[derive(PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
}

#[derive(PartialEq, Eq)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<u64>,
}

pub(crate) fn identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Address a single folder on a fixed origin. Neither a URL nor a free-form
/// continuation supplied by a remote response can select the next request.
pub fn gallery_url(folder: &str, username: &str, offset: u64) -> Result<Url, Error> {
    if !identifier(folder)
        || !identifier(username)
        || matches!(folder.to_ascii_lowercase().as_str(), "all" | "folders")
    {
        return Err(Error::Identity);
    }
    if offset > MAX_INTEGER {
        return Err(Error::Cursor);
    }
    let mut url = Url::parse("https://www.deviantart.com/api/v1/oauth2/gallery/")
        .map_err(|_| Error::Identity)?;
    url.path_segments_mut()
        .map_err(|_| Error::Identity)?
        .pop_if_empty()
        .push(folder);
    url.query_pairs_mut()
        .append_pair("username", username)
        .append_pair("mature_content", "true")
        .append_pair("with_session", "true")
        .append_pair("offset", &offset.to_string())
        .append_pair("limit", &LIMIT.to_string());
    Ok(url)
}

/// Accept only explicit nonnegative safe integers. An absent or malformed
/// size must never be treated as proof of an empty gallery.
pub fn verified_count(size: &Value) -> Option<u64> {
    let value = if let Some(s) = size.as_str() {
        let s = s.trim();
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()?
    } else if let Some(n) = size.as_u64() {
        n
    } else {
        let n = size.as_f64()?;
        if n < 0.0 || n.fract() != 0.0 || n > MAX_INTEGER as f64 {
            return None;
        }
        n as u64
    };
    (value <= MAX_INTEGER).then_some(value)
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn more(v: &Value) -> Result<bool, Error> {
    if let Some(value) = v.as_bool() {
        return Ok(value);
    }
    if let Some(value) = v.as_u64() {
        return match value {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Cursor),
        };
    }
    match text(v).map(str::to_ascii_lowercase).as_deref() {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        _ => Err(Error::Cursor),
    }
}

/// Preserve source order and duplicates. The caller decides which local
/// publication matches each ID. Exhaustion never proves full visibility.
pub fn gallery_page(payload: &Value, offset: u64) -> Result<Page, Error> {
    if offset > MAX_INTEGER {
        return Err(Error::Cursor);
    }
    let rows = ["results", "metadata", "deviations", "items"]
        .into_iter()
        .find_map(|key| payload.get(key))
        .and_then(Value::as_array)
        .ok_or(Error::Page)?;
    if rows.len() > LIMIT {
        return Err(Error::Budget);
    }
    let next = if let Some(value) = payload.get("has_more")
        && more(value)?
    {
        Some(
            verified_count(&payload["next_offset"])
                .filter(|n| *n > offset)
                .ok_or(Error::Cursor)?,
        )
    } else {
        None
    };
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let id = ["deviationid", "uuid", "id"]
            .into_iter()
            .find_map(|k| text(&row[k]))
            .filter(|id| identifier(id))
            .ok_or(Error::Identity)?;
        let title = text(&row["title"]).unwrap_or("Untitled DeviantArt work");
        if title.len() > 16_384 {
            return Err(Error::Budget);
        }
        items.push(Item {
            id: id.to_owned(),
            title: title.to_owned(),
        });
    }
    Ok(Page { items, next })
}
