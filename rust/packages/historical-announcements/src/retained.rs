//! The stored JSON must already be the sanitizer's output. Check it
//! without retaining a second copy of untrusted provider content.
use super::{SnapshotError, Value, navigation, only, within};
use regex::Regex;
use std::sync::LazyLock;
const SOURCE: usize = 1 << 20;
const SNAPSHOT: usize = 2 * SOURCE;

fn quoted(s: &str) -> String {
    serde_json::to_string(s).expect("JSON strings are serializable")
}

// Count the bytes of JSON.stringify, including escape sequences and
// Number rendering. For source data also compare each token in place.
struct Encoding<'a> {
    remaining: usize,
    expected: Option<&'a str>,
}

impl Encoding<'_> {
    fn emit(&mut self, token: &str) -> bool {
        let Some(left) = self.remaining.checked_sub(token.len()) else {
            return false;
        };
        self.remaining = left;
        if let Some(raw) = self.expected {
            let Some(rest) = raw.strip_prefix(token) else {
                return false;
            };
            self.expected = Some(rest);
        }
        true
    }

    fn matches(&mut self, v: &Value, depth: usize) -> bool {
        if depth > 128 {
            return false;
        }
        match v {
            Value::Null => self.emit("null"),
            Value::Bool(b) => self.emit(if *b { "true" } else { "false" }),
            Value::Number(n) => n
                .as_f64()
                .is_some_and(|n| self.emit(ryu_js::Buffer::new().format_finite(n))),
            Value::String(s) => s.len() <= self.remaining && self.emit(&quoted(s)),
            Value::Array(items) => {
                self.emit("[")
                    && items
                        .iter()
                        .enumerate()
                        .all(|(i, x)| (i == 0 || self.emit(",")) && self.matches(x, depth + 1))
                    && self.emit("]")
            }
            Value::Object(map) => {
                let mut last = None;
                let mut named = false;
                self.emit("{")
                    && map.iter().enumerate().all(|(i, (key, x))| {
                        // Object.keys emits integer indices before all named keys.
                        // The outer snapshot only needs the length.
                        if self.expected.is_some() {
                            if let Some(index) = key
                                .parse::<u32>()
                                .ok()
                                .filter(|n| *n != u32::MAX && n.to_string() == *key)
                            {
                                if named || last.is_some_and(|prev| prev >= index) {
                                    return false;
                                }
                                last = Some(index);
                            } else {
                                named = true
                            }
                        }
                        (i == 0 || self.emit(","))
                            && key.len() <= self.remaining
                            && self.emit(&quoted(key))
                            && self.emit(":")
                            && self.matches(x, depth + 1)
                    })
                    && self.emit("}")
            }
        }
    }
}
pub(super) fn bounded(v: &Value) -> bool {
    Encoding {
        remaining: SNAPSHOT,
        expected: None,
    }
    .matches(v, 0)
}

static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://[^\p{Zs}\x09-\x0d\u{feff}\u{2028}\u{2029}<>"']+"#)
        .expect("fixed link pattern")
});

fn safe_text(s: &str, media: bool) -> bool {
    URL.find_iter(s).all(|m| {
        let link = m.as_str().trim_end_matches(['.', ',', ';', '!', '?', ')']);
        navigation::public(link) && (!media || !link.contains(['?', '#']))
    })
}

struct Budget {
    bytes: usize,
    nodes: usize,
}
impl Budget {
    fn accepts(&mut self, v: &Value, depth: usize, media: bool) -> bool {
        if depth > 16 {
            return v.is_null();
        }
        self.nodes += 1;
        if self.nodes > 20_000 || self.bytes == 0 {
            return v.is_null();
        }
        self.bytes = self.bytes.saturating_sub(10);
        match v {
            Value::Null | Value::Bool(_) | Value::Number(_) => true,
            Value::String(s) => {
                if !within(s, self.bytes.min(100_000)) || !safe_text(s, media) {
                    return false;
                }
                let cost = quoted(s).len();
                if cost > self.bytes && !s.is_empty() {
                    return false;
                }
                self.bytes = self.bytes.saturating_sub(cost);
                true
            }
            Value::Array(items) => {
                items.len() <= 1000
                    && items
                        .iter()
                        .all(|x| self.bytes > 10 && self.accepts(x, depth + 1, media))
            }
            Value::Object(map) => map.iter().all(|(key, x)| {
                if !navigation::parameter("", key, "")
                    || matches!(key.as_str(), "__proto__" | "prototype" | "constructor")
                {
                    return false;
                }
                let cost = quoted(key).len();
                if self.bytes <= cost + 10 {
                    return false;
                }
                self.bytes -= cost;
                let media = media
                    || matches!(
                        key.as_str(),
                        "media"
                            | "attachments"
                            | "poster"
                            | "thumbnail"
                            | "image"
                            | "video"
                            | "audio"
                            | "proxy_url"
                    );
                self.accepts(x, depth + 1, media)
            }),
        }
    }
}

pub(super) fn verify(data: &Value) -> Result<(), SnapshotError> {
    use SnapshotError::*;
    let raw = data["json"]
        .as_str()
        .filter(|s| within(s, SOURCE))
        .ok_or(SourceData)?;
    if !only(data, &["format", "json", "truncated"])
        || !matches!(
            data["format"].as_str(),
            Some("tumblr" | "discord" | "deviantart")
        )
        || !data["truncated"].is_boolean()
    {
        return Err(SourceData);
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| SourceJson)?;
    let mut encoded = Encoding {
        remaining: SNAPSHOT,
        expected: Some(raw),
    };
    let mut budget = Budget {
        bytes: SOURCE,
        nodes: 0,
    };
    if !encoded.matches(&value, 0)
        || encoded.expected != Some("")
        || !budget.accepts(&value, 0, false)
    {
        return Err(UnsafeSource);
    }
    Ok(())
}
