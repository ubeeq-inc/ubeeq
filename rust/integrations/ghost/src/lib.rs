//! The editable Ghost projection. Authority, grants, workflow state and
//! remote status fields must never enter this snapshot or its fingerprint.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Members,
    Paid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditablePublication {
    pub title: String,
    pub slug: Option<String>,
    pub excerpt: Option<String>,
    pub lexical: String,
    pub visibility: Visibility,
    pub tags: Vec<String>,
    pub scheduled_at: Option<String>,
    pub feature_image_asset_id: Option<String>,
    pub canonical_url_policy: Option<String>,
    pub canonical_url: Option<String>,
}

impl EditablePublication {
    /// Preserve the original key and tag order for persisted hashes.
    pub fn snapshot(&self) -> Value {
        let optional = |field: &Option<String>| field.as_deref().unwrap_or_default().into();
        let policy = self
            .canonical_url_policy
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("ghost");
        let mut result = serde_json::Map::new();
        result.insert("title".into(), self.title.as_str().into());
        result.insert("slug".into(), optional(&self.slug));
        result.insert("excerpt".into(), optional(&self.excerpt));
        result.insert("lexical".into(), self.lexical.as_str().into());
        result.insert("visibility".into(), serde_json::json!(self.visibility));
        result.insert("tags".into(), serde_json::json!(self.tags));
        result.insert("scheduledAt".into(), optional(&self.scheduled_at));
        result.insert(
            "featureImageAssetId".into(),
            optional(&self.feature_image_asset_id),
        );
        result.insert("canonicalUrlPolicy".into(), policy.into());
        result.insert("canonicalUrl".into(), optional(&self.canonical_url));
        Value::Object(result)
    }

    pub fn publication_hash(&self) -> String {
        let input = serde_json::to_vec(&self.snapshot()).expect("editable JSON fields");
        use std::fmt::Write;
        let mut output = String::with_capacity(64);
        for byte in Sha256::digest(input) {
            write!(&mut output, "{byte:02x}").expect("write to String");
        }
        output
    }
}
