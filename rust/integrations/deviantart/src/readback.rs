//! Decode bounded, independently authenticated provider reads. These
//! operations never fetch a URL, evaluate a script or change a publication.
//! The caller checks grant ownership before and after the read and treats
//! returned markup and provider metadata as private, untrusted data.
use crate::gallery::Membership;
use serde_json::{Value, json};
mod description;
mod draft;
pub use description::read_description;
pub use draft::draft;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Identity,
    NotDraft,
    InvalidData,
    UnsupportedFormat,
    Budget,
    UnknownTags,
}

/// Raw metadata may include private provider URLs. Never expose it to a
/// client or use it to choose the transport endpoint for a follow-up.
#[derive(PartialEq)]
pub struct Observation {
    pub remote_id: String,
    pub title: String,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub metadata: Value,
}

pub(crate) fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub(crate) fn trimmed(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}')
}
fn text(value: &Value) -> Option<&str> {
    value.as_str().map(trimmed).filter(|s| !s.is_empty())
}

// Never interpret a partially decoded list as a complete replacement.
fn tag_list(tags: &Value, keys: [&str; 2]) -> Result<Vec<String>, Error> {
    tags.as_array()
        .ok_or(Error::UnknownTags)?
        .iter()
        .map(|tag| {
            tag.as_str()
                .filter(|s| !trimmed(s).is_empty())
                .or_else(|| text(&tag[keys[0]]))
                .or_else(|| text(&tag[keys[1]]))
                .map(str::to_owned)
                .ok_or(Error::UnknownTags)
        })
        .collect()
}

impl Observation {
    /// A missing draft tag list is unknown. Only a matching metadata row
    /// can turn it into a confirmed list, which may legitimately be empty.
    pub fn missing_tags_id(&self) -> Result<Option<&str>, Error> {
        if self.metadata["stash_tags_known"] != false {
            return Ok(None);
        }
        let id = self.metadata["stash_deviationid"]
            .as_str()
            .filter(|s| uuid(s))
            .ok_or(Error::UnknownTags)?;
        Ok(Some(id))
    }

    /// Use only rows from a fresh read with the same account and grant.
    pub fn supply_tags(&mut self, rows: &[Value]) -> Result<(), Error> {
        let id = self.missing_tags_id()?.ok_or(Error::UnknownTags)?;
        let mut matching = rows.iter().filter(|row| {
            text(&row["deviationid"])
                .or_else(|| text(&row["id"]))
                .is_some_and(|s| s.eq_ignore_ascii_case(id))
        });
        let row = matching.next().ok_or(Error::UnknownTags)?;
        if matching.next().is_some() {
            return Err(Error::Identity);
        }
        self.tags = tag_list(&row["tags"], ["tag_name", "name"])?;
        self.metadata["stash_tags_known"] = json!(true);
        Ok(())
    }
}

/// Normalize a successful merged summary, metadata and optional text body
/// for exactly one deviation. Extended fields and confirmed empty gallery
/// lists remain distinct from unavailable information.
pub fn deviation(expected_id: &str, mut item: Value) -> Result<Observation, Error> {
    if !uuid(expected_id)
        || !text(&item["deviationid"]).is_some_and(|id| id.eq_ignore_ascii_case(expected_id))
    {
        return Err(Error::Identity);
    }
    let title = text(&item["title"])
        .unwrap_or("Untitled DeviantArt work")
        .to_owned();
    let body = &item["text_content"];
    let description = [
        &item["description"],
        &item["description_html"],
        &item["html"],
        &item["excerpt"],
        &item["artist_comments"],
        &body["body"]["html"],
        &body["body"]["text"],
        &body["html"],
        &body["text"],
    ]
    .into_iter()
    .find_map(text)
    .map(str::to_owned);
    let tags = match &item["tags"] {
        Value::Null => vec![],
        list => tag_list(list, ["name", "tag_name"])?,
    };
    let membership = Membership::observed(&item);
    item["galleryMembershipKnown"] = json!(membership.known);
    if let Some(featured) = membership.featured {
        item["feature"] = json!(featured);
    }
    item["deviationid"] = json!(expected_id);
    Ok(Observation {
        remote_id: expected_id.to_owned(),
        title,
        description,
        tags,
        metadata: item,
    })
}
