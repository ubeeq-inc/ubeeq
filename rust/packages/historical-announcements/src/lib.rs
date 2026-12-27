//! Validate normalized historical announcement content without fetching
//! links, inspecting media bytes or changing the supplied snapshot.
//! Hosts must independently authorize every existing archived asset.
use serde_json::Value;
use std::collections::HashSet;

mod navigation;
mod retained;

/// Stable client messages match the original historical announcement contract.
/// Errors never include submitted content or transport details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    InvalidSnapshot,
    Bounds,
    SourceData,
    SourceJson,
    UnsafeSource,
    Attachment,
    Block,
    Layout,
}

impl SnapshotError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidSnapshot => {
                "Historical snapshots must contain only bounded normalized content."
            }
            Self::Bounds => "Historical content exceeds snapshot bounds.",
            Self::SourceData => "Invalid retained source data.",
            Self::SourceJson => "Invalid retained source JSON.",
            Self::UnsafeSource => "Retained source data must be sanitized.",
            Self::Attachment => "Invalid historical attachment.",
            Self::Block => "Invalid historical content block.",
            Self::Layout => "Invalid historical links or layout.",
        }
    }
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
impl std::error::Error for SnapshotError {}

fn only(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|object| object.keys().all(|key| keys.contains(&key.as_str())))
}

fn within(s: &str, limit: usize) -> bool {
    s.len() <= limit || s.encode_utf16().take(limit + 1).count() <= limit
}

fn identifier(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| within(s, 1000) && s.chars().any(|c| !navigation::space(c)))
}

// The JS wire representation treats 1.0 as an integer. Number positions
// must also remain unambiguous after a JSON round trip.
fn index(value: &Value) -> Option<u64> {
    value
        .as_f64()
        .filter(|n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(n))
        .map(|n| n as u64)
}
fn list(v: &Value, max: usize) -> Option<&[Value]> {
    v.as_array()
        .filter(|items| items.len() <= max)
        .map(Vec::as_slice)
}

fn attachment(a: &Value, ids: &mut HashSet<String>, positions: &mut HashSet<u64>) -> bool {
    only(
        a,
        &[
            "id",
            "position",
            "kind",
            "mediaType",
            "sourceUrl",
            "altText",
            "mimeType",
            "filename",
            "bytes",
            "archive",
            "managedAssetId",
            "reason",
        ],
    ) && identifier(&a["id"]).is_some_and(|id| ids.insert(id.to_owned()))
        && index(&a["position"]).is_some_and(|p| positions.insert(p))
        && matches!(
            a["kind"].as_str(),
            Some("source_attachment" | "embed_preview")
        )
        && matches!(
            a["mediaType"].as_str(),
            Some("image" | "audio" | "video" | "file" | "unknown")
        )
        && matches!(
            a["archive"].as_str(),
            Some("not_requested" | "pending" | "archived" | "failed" | "excluded")
        )
        && a.get("sourceUrl")
            .is_none_or(|v| v.as_str().is_some_and(navigation::media))
        && if a["archive"] == "archived" {
            identifier(&a["managedAssetId"]).is_some()
        } else {
            a.get("managedAssetId").is_none()
        }
        && a.get("bytes").is_none_or(|v| index(v).is_some())
}

fn link(v: &Value) -> bool {
    v.as_str().is_some_and(navigation::public)
}

fn valid_format(f: &Value, length: usize) -> bool {
    let (Some(start), Some(end)) = (index(&f["start"]), index(&f["end"])) else {
        return false;
    };
    only(f, &["type", "start", "end", "url", "color"])
        && identifier(&f["type"]).is_some()
        && start < end
        && end <= length as u64
        && f.get("url").is_none_or(link)
        && f.get("color").is_none_or(|v| {
            v.as_str().is_some_and(|s| {
                s.len() == 7
                    && s.strip_prefix('#')
                        .is_some_and(|hex| hex.bytes().all(|c| c.is_ascii_hexdigit()))
            })
        })
}

fn block(b: &Value, ids: &HashSet<String>) -> bool {
    if !only(
        b,
        &[
            "kind",
            "text",
            "url",
            "attachmentId",
            "reason",
            "subtype",
            "indent",
            "formatting",
            "syntax",
        ],
    ) || !matches!(
        b["kind"].as_str(),
        Some("text" | "link" | "attachment" | "embed" | "unsupported")
    ) || b
        .get("text")
        .is_some_and(|v| !v.as_str().is_some_and(|s| within(s, 100_000)))
        || b.get("url").is_some_and(|v| !link(v))
        || b.get("subtype")
            .is_some_and(|v| !v.as_str().is_some_and(|s| within(s, 100)))
        || b.get("indent")
            .is_some_and(|v| index(v).is_none_or(|n| n > 20))
        || b.get("syntax").is_some_and(|v| v != "discord_markdown")
        || b.get("attachmentId")
            .is_some_and(|v| !v.as_str().is_some_and(|id| ids.contains(id)))
        || (b["kind"] == "attachment" && b.get("attachmentId").is_none())
        || (b["kind"] == "unsupported" && identifier(&b["reason"]).is_none())
    {
        return false;
    }
    // Offsets use Array.from(text), while the text limit uses UTF-16.
    b.get("formatting").is_none_or(|raw| {
        let length = b["text"].as_str().unwrap_or_default().chars().count();
        list(raw, 1000).is_some_and(|formats| formats.iter().all(|f| valid_format(f, length)))
    })
}

fn row(v: &Value, count: usize) -> bool {
    only(v, &["kind", "blockIndexes"])
        && matches!(v["kind"].as_str(), Some("rows" | "carousel"))
        && list(&v["blockIndexes"], 100).is_some_and(|indexes| {
            indexes
                .iter()
                .all(|i| index(i).is_some_and(|n| n < count as u64))
        })
}

/// Check the same field, size, attachment, source and navigation constraints
/// as validateHistoricalSnapshot. Supply a parsed snapshot with JSON map
/// order preserved. No embedded content is executed.
pub fn validate_snapshot(snapshot: &Value) -> Result<(), SnapshotError> {
    use SnapshotError::*;
    if !only(
        snapshot,
        &[
            "blocks",
            "attachments",
            "layout",
            "links",
            "tags",
            "sourceData",
        ],
    ) || !retained::bounded(snapshot)
    {
        return Err(InvalidSnapshot);
    }
    let blocks = list(&snapshot["blocks"], 100).ok_or(Bounds)?;
    let attachments = list(&snapshot["attachments"], 50).ok_or(Bounds)?;
    let links = list(&snapshot["links"], 100).ok_or(Bounds)?;
    let tags = list(&snapshot["tags"], 100).ok_or(Bounds)?;
    let layout = list(&snapshot["layout"], 100).ok_or(Bounds)?;
    if let Some(value) = snapshot
        .get("sourceData")
        .filter(|v| !v.is_null() && *v != false && *v != "" && v.as_f64() != Some(0.0))
    {
        retained::verify(value)?;
    }
    let mut ids = HashSet::new();
    let mut positions = HashSet::new();
    if !attachments
        .iter()
        .all(|a| attachment(a, &mut ids, &mut positions))
    {
        return Err(Attachment);
    }
    if !blocks.iter().all(|b| block(b, &ids)) {
        return Err(Block);
    }
    if !links.iter().all(link)
        || !tags
            .iter()
            .all(|v| v.as_str().is_some_and(|s| within(s, 200)))
        || !layout.iter().all(|v| row(v, blocks.len()))
    {
        return Err(Layout);
    }
    Ok(())
}
