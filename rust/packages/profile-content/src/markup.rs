use super::{prefix, trim};
use regex::{Captures, Regex};
use std::{borrow::Cow, sync::LazyLock};

static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u:&(?:nbsp|quot|#0*39|apos|lt|gt|amp);)").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
static BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u:<br)[\s\uFEFF&&[^\u0085]]*/?>").unwrap());

fn decode(input: &str) -> Cow<'_, str> {
    ENTITY.replace_all(input, |capture: &Captures<'_>| {
        match capture[0].as_bytes()[1].to_ascii_lowercase() {
            b'n' => " ",
            b'q' => "\"",
            b'#' => "'",
            b'l' => "<",
            b'g' => ">",
            b'a' if capture[0].len() == 6 => "'",
            _ => "&",
        }
    })
}

fn text(out: &mut String, raw: &str, left: &mut usize) {
    // The source tokenizer also discards an unterminated tag when it
    // starts a token. An embedded stray '<' is escaped as ordinary text.
    if raw.is_empty() || raw.starts_with('<') || *left == 0 {
        return;
    }
    let decoded = decode(raw);
    let (limited, used) = prefix(&decoded, *left);
    *left -= used;
    // The retained escaping operation decodes its input once more.
    for c in decode(&limited).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            c => out.push(c),
        }
    }
}

fn tag(raw: &str) -> &'static str {
    let inner = &raw[1..raw.len() - 1];
    let closing = inner.starts_with('/');
    let name = inner.strip_prefix('/').unwrap_or(inner);
    let end = name
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let (name, rest) = name.split_at(end);
    let rest = trim(rest);
    match name.to_ascii_lowercase().as_str() {
        "br" if !closing && (rest.is_empty() || rest == "/") => "<br>",
        "strong" | "b" if rest.is_empty() => {
            if closing {
                "</strong>"
            } else {
                "<strong>"
            }
        }
        "em" | "i" if rest.is_empty() => {
            if closing {
                "</em>"
            } else {
                "<em>"
            }
        }
        "u" if rest.is_empty() => {
            if closing {
                "</u>"
            } else {
                "<u>"
            }
        }
        "div" | "p" | "li" if closing => "<br>",
        _ => "",
    }
}

/// Keep only the core inline formatting and canonical line breaks. The
/// text budget counts UTF-16 units after a single entity decoding pass.
/// A boundary inside a surrogate pair is represented by U+FFFD.
pub fn sanitize_limited_rich_text(value: &str, max_text_length: usize) -> Option<String> {
    let source = trim(value);
    let mut output = String::new();
    let mut left = max_text_length;
    let mut start = 0;
    for matched in TAG.find_iter(source) {
        text(&mut output, &source[start..matched.start()], &mut left);
        let normalized = tag(matched.as_str());
        if normalized != "<br>" || !output.ends_with("<br><br>") {
            output.push_str(normalized);
        }
        start = matched.end();
    }
    text(&mut output, &source[start..], &mut left);
    while output.ends_with("<br>") {
        output.truncate(output.len() - 4);
    }
    (!output.is_empty()).then_some(output)
}

/// Convert limited markup to plain text. Render the result as text only.
pub fn limited_rich_text_to_plain_text(value: &str) -> String {
    let breaks = BREAK.replace_all(value, "\n");
    decode(&TAG.replace_all(&breaks, "")).into_owned()
}
