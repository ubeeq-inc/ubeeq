//! The local Work projection and the separate plain-text representation
//! used for artist comments. No document, embed or link is fetched.
use ego_tree::NodeRef;
use icu_normalizer::ComposingNormalizer;
use regex::Regex;
use scraper::{Html, Node};
use serde_json::Value;
use std::sync::LazyLock;
use url::Url;

type Entry<'a> = NodeRef<'a, Node>;
const LIMIT: usize = 1_048_576;
const SPACE: &str = r"[\x09-\x0d \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]";
const GROUP: &str = r"(?:p|h[1-3]|blockquote|pre|ul|ol|li|hr)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidWork,
    InputBudget,
    StructureBudget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub title: String,
    pub description: String,
}

fn space(c: char) -> bool {
    c == '\u{feff}' || c.is_whitespace() && c != '\u{85}'
}
fn trim(s: &str) -> &str {
    s.trim_matches(space)
}
fn collapse(s: &str) -> String {
    let mut before = false;
    s.chars()
        .filter_map(|c| {
            let white = space(c);
            let out = if !white {
                Some(c)
            } else {
                (!before).then_some(' ')
            };
            before = white;
            out
        })
        .collect()
}
pub fn title(s: &str) -> String {
    trim(&collapse(&ComposingNormalizer::new_nfc().normalize(s))).to_owned()
}

fn escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn link(input: &str) -> String {
    match Url::parse(input) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https" | "mailto")
                && url.username().is_empty()
                && url.password().is_none() =>
        {
            url.into()
        }
        Err(_) if input.starts_with('#') => input.to_owned(),
        _ => String::new(),
    }
}
fn block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "section"
            | "article"
            | "blockquote"
            | "pre"
            | "ul"
            | "ol"
            | "li"
            | "hr"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}
fn parse(input: &str) -> Result<(Html, bool), Error> {
    let tree = Html::parse_fragment(input);
    // html5ever inserts a synthetic html element above the fragment.
    let mut pending: Vec<_> = tree.root_element().children().map(|n| (n, 1)).collect();
    let mut visited = 0;
    let mut blocks = false;
    while let Some((n, depth)) = pending.pop() {
        visited += 1;
        if visited > 50_000 || depth > 128 {
            return Err(Error::StructureBudget);
        }
        if let Some(element) = n.value().as_element() {
            blocks |= block(element.name());
        }
        pending.extend(n.children().map(|child| (child, depth + 1)));
    }
    Ok((tree, blocks))
}

fn render(node: Entry<'_>, pre: bool, blocks: bool) -> String {
    if let Some(text) = node.value().as_text() {
        let value = ComposingNormalizer::new_nfc()
            .normalize(text)
            .replace('\u{a0}', " ");
        if pre {
            return escape(&value);
        }
        if blocks {
            return escape(&collapse(&value));
        }
        return value
            .replace("\r\n", "\n")
            .split(['\n', '\r'])
            .map(|line| escape(&collapse(line)))
            .collect::<Vec<_>>()
            .join("<br>");
    }
    let Some(el) = node.value().as_element() else {
        return String::new();
    };
    let tag = el.name();
    if matches!(tag, "script" | "style" | "template" | "iframe" | "object") {
        return String::new();
    }
    let attr = |k| el.attr(k).unwrap_or("");
    let content: String = node
        .children()
        .map(|n| render(n, pre || tag == "pre", blocks))
        .collect();
    let container = matches!(tag, "div" | "section" | "article");
    match tag {
        "br" | "hr" => format!("<{tag}>"),
        "a" => {
            let url = link(attr("href"));
            if url.is_empty() {
                content
            } else {
                format!("<a href=\"{}\">{content}</a>", escape(&url))
            }
        }
        "img" => {
            let src = link(attr("src"));
            let alt = escape(attr("alt"));
            if src.starts_with("https:") || src.starts_with("http:") {
                format!("<img src=\"{}\" alt=\"{alt}\">", escape(&src))
            } else {
                alt
            }
        }
        "b" | "strong" | "i" | "em" | "u" | "s" | "strike" | "del" | "code" => {
            let tag = match tag {
                "b" => "strong",
                "i" => "em",
                "strike" | "del" => "s",
                other => other,
            };
            format!("<{tag}>{content}</{tag}>")
        }
        _ if container
            && node
                .children()
                .any(|n| n.value().as_element().is_some_and(|e| block(e.name()))) =>
        {
            trim(&content).to_owned()
        }
        _ if block(tag) => {
            let tag = match tag {
                "h4" | "h5" | "h6" => "h3",
                _ if container => "p",
                other => other,
            };
            let body = if tag == "pre" {
                &content
            } else {
                trim(&content).trim_end_matches("<br>")
            };
            if body.is_empty() {
                String::new()
            } else {
                format!("<{tag}>{body}</{tag}>")
            }
        }
        _ => content,
    }
}

/// Produce the normalized rich description used for local review and
/// comparison. Paragraph breaks survive a reader that removes wrappers.
pub fn description(input: &str) -> Result<String, Error> {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[A-Za-z][^>]*>").unwrap());
    static PARAGRAPH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\r?\n{SPACE}*\r?\n")).unwrap());
    static BREAK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"(</{GROUP}>|<hr>){SPACE}+(<{GROUP}>)")).unwrap());
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<(?:p|h[1-3]|blockquote|pre|ul|ol|hr)>").unwrap());
    if input.encode_utf16().count() > LIMIT {
        return Err(Error::InputBudget);
    }
    if trim(input).is_empty() {
        return Ok(String::new());
    }
    let plain;
    let source = if MARKUP.is_match(input) {
        trim(input)
    } else {
        plain = PARAGRAPH
            .split(input)
            .map(|p| {
                format!(
                    "<p>{}</p>",
                    escape(p).replace("\r\n", "\n").replace('\n', "<br>")
                )
            })
            .collect::<String>();
        &plain
    };
    let (tree, blocks) = parse(source)?;
    let html: String = tree
        .root_element()
        .children()
        .map(|n| render(n, false, blocks))
        .collect();
    let mut html = trim(&html).to_owned();
    // Consecutive horizontal rules may share a match boundary.
    while BREAK.is_match(&html) {
        html = BREAK.replace_all(&html, "$1$2").into_owned();
    }
    let html = html.replace("</p><p>", "<br><br>");
    if html.is_empty() || BLOCK.is_match(&html) {
        Ok(html)
    } else {
        Ok(format!("<p>{html}</p>"))
    }
}

fn fragment(item: &Value) -> String {
    let field = |name: &str| item[name].as_str().unwrap_or("");
    let kind = field("type");
    if kind == "divider" {
        return "<hr>".into();
    }
    if kind == "embed" {
        let url = link(field("url"));
        if url.is_empty() {
            return String::new();
        }
        let label = [field("title"), field("label")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(&url);
        return format!("<p><a href=\"{}\">{}</a></p>", escape(&url), escape(label));
    }
    let tag = match kind {
        "heading" => match item["level"].as_i64() {
            Some(n) if n < 0 || n == 1 => "h1",
            Some(3..) => "h3",
            _ => "h2",
        },
        "quote" => "blockquote",
        _ => "p",
    };
    let body = item["html"].as_str().map(str::to_owned).unwrap_or_else(|| {
        let raw = if field("quote").is_empty() {
            field("text")
        } else {
            field("quote")
        };
        escape(raw).replace("\r\n", "\n").replace('\n', "<br>")
    });
    format!("<{tag}>{body}</{tag}>")
}

/// Return the portable projection of a supported authored body. A host
/// that prefers an explicit description can use this as its fallback.
pub fn body(work: &Value) -> Result<Option<String>, Error> {
    let Some(items) = work["body"].as_array() else {
        return Ok(None);
    };
    if items.is_empty()
        || !items.iter().all(|v| {
            matches!(
                v["type"].as_str(),
                Some("paragraph" | "heading" | "divider" | "embed" | "quote")
            )
        })
    {
        return Ok(None);
    }
    let mut raw = String::new();
    for item in items {
        if !matches!(item["type"].as_str(), Some("divider" | "embed"))
            && item.get("html").is_some_and(|v| !v.is_string())
        {
            return Err(Error::InvalidWork);
        }
        raw.push_str(&fragment(item));
        if raw.len() > LIMIT * 4 {
            return Err(Error::InputBudget);
        }
    }
    Ok(Some(description(&raw)?))
}

/// The gallery projection prefers an authored body over a stale description.
pub fn project(work: &Value) -> Result<Metadata, Error> {
    let title = title(work["title"].as_str().ok_or(Error::InvalidWork)?);
    let description = match body(work)? {
        Some(body) => body,
        None if work["description"].is_null() => String::new(),
        None => description(work["description"].as_str().ok_or(Error::InvalidWork)?)?,
    };
    Ok(Metadata { title, description })
}

mod observed;
pub use observed::{Observation, comparable, compare};
mod plain;
pub use plain::{plain_html, plain_text, submission};
