//! Validate the same inert fields as a normalized historical snapshot.
//! Reject provider claims about owned storage. Only ingestion can assign it.
use crate::privacy;
use crate::{bounded::measured, valid_text};
use serde_json::Value;
use std::collections::HashSet;

pub(super) fn only(v: &Value, keys: &str) -> bool {
    v.as_object().is_some_and(|row| {
        row.keys()
            .all(|k| keys.split_ascii_whitespace().any(|key| k == key))
    })
}
fn number(v: &Value, maximum: u64) -> Option<u64> {
    let n = v.as_f64()?;
    (n >= 0. && n <= maximum as f64 && n.fract() == 0.).then_some(n as u64)
}
pub(super) fn unsigned(v: &Value) -> Option<u64> {
    number(v, 9_007_199_254_740_991)
}
pub(super) fn text(v: &Value, n: usize) -> bool {
    v.as_str().is_some_and(|s| s.encode_utf16().count() <= n)
}
pub(super) fn list(v: &Value, n: usize) -> Option<&[Value]> {
    v.as_array().filter(|l| l.len() <= n).map(Vec::as_slice)
}
fn reference(v: &Value) -> bool {
    v.as_str().is_some_and(privacy::reference)
}
pub(super) fn optional_url(v: &Value, key: &str) -> bool {
    v.get(key).is_none_or(reference)
}
fn format(v: &Value, length: u64) -> bool {
    let (Some(start), Some(end)) = (number(&v["start"], length), number(&v["end"], length)) else {
        return false;
    };
    only(v, "type start end url color")
        && start < end
        && v["type"].as_str().is_some_and(|t| valid_text(t, 1000))
        && optional_url(v, "url")
        && v.get("color").is_none_or(|color| {
            color
                .as_str()
                .and_then(|s| s.strip_prefix('#'))
                .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}

fn block(b: &Value, ids: &HashSet<&str>) -> bool {
    if !only(
        b,
        "kind text url attachmentId reason subtype indent formatting syntax",
    ) || !matches!(
        b["kind"].as_str(),
        Some("text" | "link" | "attachment" | "embed" | "unsupported")
    ) || b.get("text").is_some_and(|s| !text(s, 100_000))
        || b.get("subtype").is_some_and(|s| !text(s, 100))
        || b.get("syntax").is_some_and(|s| s != "discord_markdown")
        || b.get("indent").is_some_and(|v| number(v, 20).is_none())
        || !optional_url(b, "url")
        || b["kind"] == "attachment" && b.get("attachmentId").is_none()
        || b.get("attachmentId")
            .is_some_and(|v| v.as_str().is_none_or(|id| !ids.contains(id)))
        || b["kind"] == "unsupported" && !b["reason"].as_str().is_some_and(|s| valid_text(s, 1000))
        || b.get("reason").is_some_and(|s| !text(s, 1000))
    {
        return false;
    }
    let length = b["text"].as_str().unwrap_or_default().chars().count() as u64;
    b.get("formatting").is_none_or(|items| {
        list(items, 1000).is_some_and(|items| items.iter().all(|v| format(v, length)))
    })
}

fn data(d: &Value, provider: &str) -> bool {
    only(d, "format json truncated")
        && d["format"] == provider
        && d["truncated"].is_boolean()
        && d["json"].as_str().is_some_and(privacy::source_data)
}

pub(super) fn valid(v: &Value, provider: &str) -> bool {
    if !only(v, "blocks attachments layout links tags sourceData")
        || measured(v, 2 * 1024 * 1024).is_none()
        || v.get("sourceData").is_some_and(|d| !data(d, provider))
    {
        return false;
    }
    let (Some(blocks), Some(attachments), Some(layout), Some(links), Some(tags)) = (
        list(&v["blocks"], 100),
        list(&v["attachments"], 50),
        list(&v["layout"], 100),
        list(&v["links"], 100),
        list(&v["tags"], 100),
    ) else {
        return false;
    };
    let mut ids = HashSet::new();
    let mut positions = HashSet::new();
    for a in attachments {
        let (Some(id), Some(pos)) = (a["id"].as_str(), unsigned(&a["position"])) else {
            return false;
        };
        if !only(
            a,
            "id position kind mediaType sourceUrl altText mimeType filename bytes archive reason",
        ) || !valid_text(id, 1000)
            || !ids.insert(id)
            || !positions.insert(pos)
            || !matches!(
                a["kind"].as_str(),
                Some("source_attachment" | "embed_preview")
            )
            || !matches!(
                a["mediaType"].as_str(),
                Some("image" | "video" | "audio" | "file" | "unknown")
            )
            || !matches!(
                a["archive"].as_str(),
                Some("not_requested" | "excluded" | "failed")
            )
            || a.get("sourceUrl")
                .is_some_and(|v| v.as_str().is_none_or(|s| !privacy::media(s)))
            || a.get("bytes").is_some_and(|b| unsigned(b).is_none())
            || ["altText", "mimeType", "filename", "reason"]
                .iter()
                .any(|k| a.get(*k).is_some_and(|s| !text(s, 100_000)))
        {
            return false;
        }
    }
    blocks.iter().all(|v| block(v, &ids))
        && links.iter().all(reference)
        && tags.iter().all(|s| text(s, 200))
        && layout.iter().all(|row| {
            only(row, "kind blockIndexes")
                && matches!(row["kind"].as_str(), Some("rows" | "carousel"))
                && list(&row["blockIndexes"], 100).is_some_and(|indices| {
                    indices
                        .iter()
                        .all(|n| unsigned(n).is_some_and(|i| i < blocks.len() as u64))
                })
        })
}
