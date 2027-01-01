//! Inspect the complete target record only. A missing or conflicting flag
//! is unknown and must never be treated as a negative observation.
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::sync::LazyLock;
use url::Url;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicAiLabels {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_ai_generated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_ai: Option<bool>,
}

const LIMIT: usize = 5_000;
static RECORD: LazyLock<Regex> = LazyLock::new(|| {
    // Capture the numeric literal without inserting URL data in a regex.
    // The opening brace, colon and member separator must occur in this order.
    let ws = r"[\t\n\x0b\x0c\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*";
    Regex::new(&format!(
        r#"\{{{ws}"deviationId"{ws}:{ws}([0-9]+){ws}[,}}]"#
    ))
    .expect("static record prefix")
});

fn object(source: &str) -> Option<Value> {
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut units = 0;
    for (at, c) in source.char_indices() {
        units += c.len_utf16();
        if units > LIMIT {
            return None;
        }
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
        } else {
            match c {
                '"' => quoted = true,
                '{' => depth += 1,
                '}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return serde_json::from_str(&source[..=at]).ok();
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn parse(html: &str, url: &str) -> Option<PublicAiLabels> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https" || !(host == "deviantart.com" || host.ends_with(".deviantart.com")) {
        return None;
    }
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let (_, id) = path.rsplit_once('-')?;
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let page = html.replace("\\\"", "\"");
    let mut found = None;
    for capture in RECORD.captures_iter(&page) {
        if &capture[1] != id {
            continue;
        }
        let record = object(&page[capture.get(0)?.start()..])?;
        // JSON.parse stores numeric IDs as Number. Reject an ID rounded
        // to a different string, including one outside exact precision.
        let number = record["deviationId"].as_f64()?;
        if ryu_js::Buffer::new().format_finite(number) != id {
            return None;
        }
        let labels = PublicAiLabels {
            is_ai_generated: record["isAiGenerated"].as_bool(),
            no_ai: record["isAiUseDisallowed"].as_bool(),
        };
        if found.is_some_and(|other| other != labels) {
            return None;
        }
        found = Some(labels);
    }
    found
}

/// Parse a supplied page snapshot. Only a matching HTTPS DeviantArt page
/// and an unambiguous record with boolean labels can supply evidence.
pub fn public_ai_labels(html: &str, external_url: &str) -> PublicAiLabels {
    parse(html, external_url).unwrap_or_default()
}
