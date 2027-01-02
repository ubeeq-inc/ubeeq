use crate::{Code, Error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Privacy {
    Private,
    Unlisted,
    Public,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Metadata {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub category_id: String,
    pub privacy: Privacy,
    pub made_for_kids: bool,
    // Older retained uploads can predate this declaration. A supplied
    // declaration must be boolean, including when replayed from storage.
    #[serde(
        default,
        deserialize_with = "declared",
        skip_serializing_if = "Option::is_none"
    )]
    pub contains_synthetic_media: Option<bool>,
    pub notify_subscribers: bool,
}

fn declared<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

impl Metadata {
    pub fn validate(&self, mime: &str) -> Result<(), Error> {
        let title = self
            .title
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if title.is_empty()
            || units(&self.title) > 100
            || units(&self.description) > 5000
            || self.tags.len() > 100
            || self.tags.iter().any(|t| {
                t.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .is_empty()
                    || units(t) > 500
            })
            || self
                .tags
                .iter()
                .map(|t| units(t) + if t.contains(' ') { 2 } else { 0 })
                .sum::<usize>()
                + self.tags.len().saturating_sub(1)
                > 500
            || self.category_id.is_empty()
            || !self.category_id.bytes().all(|c| c.is_ascii_digit())
            || !mime.split_once('/').is_some_and(|(kind, sub)| {
                kind.eq_ignore_ascii_case("video")
                    && !sub.is_empty()
                    && sub
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
            })
        {
            return Err(Code::InvalidInput.into());
        }
        Ok(())
    }

    pub(crate) fn payload(&self) -> Value {
        let mut body = json!({
            "snippet":{"title":self.title,"description":self.description,"tags":self.tags,"categoryId":self.category_id},
            "status":{"privacyStatus":self.privacy,"selfDeclaredMadeForKids":self.made_for_kids}
        });
        if let Some(v) = self.contains_synthetic_media {
            body["status"]["containsSyntheticMedia"] = json!(v);
        }
        body
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    Pending,
    Ready,
    Failed,
    ChannelMismatch,
    PolicyMismatch,
}

/// Keep remote processing separate from acceptance of the last chunk.
pub struct Video(pub(crate) Value);
impl Video {
    pub fn verify(&self, channel: &str, metadata: &Metadata) -> Verification {
        let row = &self.0;
        if channel.trim().is_empty() || row["snippet"]["channelId"] != channel {
            return Verification::ChannelMismatch;
        }
        let status = &row["status"];
        let processing = row["processingDetails"]["processingStatus"].as_str();
        let upload = status["uploadStatus"].as_str();
        if matches!(processing, Some("failed" | "terminated"))
            || matches!(upload, Some("failed" | "rejected" | "deleted"))
        {
            return Verification::Failed;
        }
        if processing != Some("succeeded") && upload != Some("processed") {
            return Verification::Pending;
        }
        if status["privacyStatus"] != json!(metadata.privacy)
            || status["selfDeclaredMadeForKids"] != metadata.made_for_kids
            || metadata.contains_synthetic_media.is_some_and(|flag| {
                match status.get("containsSyntheticMedia") {
                    Some(value) => value.as_bool() != Some(flag),
                    None => flag,
                }
            })
        {
            return Verification::PolicyMismatch;
        }
        Verification::Ready
    }
}
