//! The text representation used when an editor sends a plain description.
//! Compare like with like while preserving the targets of labelled links.
//! Output is untrusted text. It must be escaped before use in a document.
use crate::{trim, whitespace};
use ego_tree::NodeRef;
use regex::Regex;
use scraper::{Html, Node};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;
use url::Url;

const MAX_UNITS: usize = 1_048_576;
const MAX_NODES: usize = 50_000;
const MAX_DEPTH: usize = 128;
const LIMIT: &str = "Description exceeds its structure budget.";
type Child<'a> = NodeRef<'a, Node>;

fn collapse(s: &str, keep_lines: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut spaced = false;
    for c in s.nfc() {
        if keep_lines && c == '\n' {
            out.push_str("<br>");
            spaced = false;
        } else if whitespace(c) {
            if !spaced {
                out.push(' ');
            }
            spaced = true;
        } else {
            out.push(c);
            spaced = false;
        }
    }
    out
}

/// Canonical title for a provider comparison. Case and punctuation matter.
pub fn title(s: &str) -> String {
    collapse(trim(s), false)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn link(value: &str) -> Option<String> {
    if value.starts_with('#') {
        return Some(value.into());
    }
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https" | "mailto")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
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

fn parsed(source: &str) -> Result<(Html, bool), &'static str> {
    let tree = Html::parse_fragment(source);
    let mut blocks = false;
    let mut count = 0;
    let mut pending: Vec<_> = tree
        .root_element()
        .children()
        .map(|c| (c, 1, false))
        .collect();
    while let Some((node, depth, inert)) = pending.pop() {
        count += 1;
        if count > MAX_NODES || depth > MAX_DEPTH {
            return Err(LIMIT);
        }
        // Template contents occupy a detached document fragment. Count
        // them toward the budget but ignore their layout for visible text.
        let tag = node.value().as_element().map(|el| el.name());
        blocks |= !inert && tag.is_some_and(block);
        let hidden = inert || tag == Some("template");
        pending.extend(node.children().map(|c| (c, depth + 1, hidden)));
    }
    Ok((tree, blocks))
}

fn source(s: &str) -> String {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[A-Za-z][^>]*>").unwrap());
    static PARAGRAPHS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\r?\n[\x09-\x0d \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]*\r?\n",
        )
        .unwrap()
    });
    if MARKUP.is_match(s) {
        return trim(s).into();
    }
    let mut html = String::new();
    for part in PARAGRAPHS.split(s) {
        html.push_str("<p>");
        html.push_str(&escape(part).replace("\r\n", "\n").replace('\n', "<br>"));
        html.push_str("</p>");
    }
    html
}

// Make paragraph boundaries explicit before parsing the comparison text.
// The second parse also applies HTML rules to nested blocks and entities.
fn render(node: Child<'_>, blocks: bool, pre: bool) -> String {
    if let Some(value) = node.value().as_text() {
        let text = value.nfc().collect::<String>().replace('\u{a0}', " ");
        return if pre {
            escape(&text)
        } else if blocks {
            escape(&collapse(&text, false))
        } else {
            collapse(&escape(&text), true)
        };
    }
    let Some(el) = node.value().as_element() else {
        return String::new();
    };
    let tag = el.name();
    match tag {
        "script" | "style" | "template" | "iframe" | "object" => return String::new(),
        "br" | "hr" => return format!("<{tag}>"),
        "img" => {
            let alt = escape(el.attr("alt").unwrap_or_default());
            return match el.attr("src").and_then(link) {
                Some(src) if src.starts_with("http:") || src.starts_with("https:") => {
                    format!("<img src=\"{}\" alt=\"{alt}\">", escape(&src))
                }
                _ => alt,
            };
        }
        _ => (),
    }
    let body: String = node
        .children()
        .map(|c| render(c, blocks, pre || tag == "pre"))
        .collect();
    let pair = |name: &str, contents: &str| format!("<{name}>{contents}</{name}>");
    match tag {
        "a" => {
            if let Some(target) = el.attr("href").and_then(link) {
                format!("<a href=\"{}\">{body}</a>", escape(&target))
            } else {
                body
            }
        }
        "strong" | "b" => pair("strong", &body),
        "em" | "i" => pair("em", &body),
        "s" | "strike" | "del" => pair("s", &body),
        "u" | "code" => pair(tag, &body),
        "div" | "article" | "section"
            if node
                .children()
                .any(|c| c.value().as_element().is_some_and(|e| block(e.name()))) =>
        {
            trim(&body).to_owned()
        }
        _ if block(tag) => {
            let name = match tag {
                "div" | "article" | "section" => "p",
                "h4" | "h5" | "h6" => "h3",
                other => other,
            };
            let text = if name == "pre" {
                &body
            } else {
                trim(&body).trim_end_matches("<br>")
            };
            if text.is_empty() {
                String::new()
            } else {
                pair(name, text)
            }
        }
        _ => body,
    }
}

fn canonical(s: &str) -> Result<String, &'static str> {
    if s.encode_utf16().count() > MAX_UNITS {
        return Err("Description exceeds its input budget.");
    }
    if trim(s).is_empty() {
        return Ok(String::new());
    }
    let (tree, blocks) = parsed(&source(s))?;
    let body: String = tree
        .root_element()
        .children()
        .map(|n| render(n, blocks, false))
        .collect();
    let mut normalized = String::new();
    let mut after_block = false;
    let mut has_container = false;
    for token in trim(&body).split_inclusive('>') {
        // All text and attributes have already been escaped. A token can
        // contain both the last characters of a paragraph and its end tag.
        let (before, name) = token
            .strip_suffix('>')
            .and_then(|v| v.rsplit_once('<'))
            .unwrap_or((token, ""));
        let open = block(name);
        has_container |= open && name != "li";
        if after_block && open && trim(before).is_empty() {
            normalized.push_str(&token[before.len()..]);
        } else {
            normalized.push_str(token);
        }
        after_block = name == "hr" || name.strip_prefix('/').is_some_and(block);
    }
    let html = normalized.replace("</p><p>", "<br><br>");
    Ok(if has_container || html.is_empty() {
        html
    } else {
        format!("<p>{html}</p>")
    })
}

#[derive(Default)]
struct Lines {
    output: String,
    pending: usize,
}
impl Lines {
    fn boundary(&mut self, n: usize) {
        self.pending = self.pending.max(n);
    }
    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.pending > 0 && !self.output.is_empty() {
            let count = self
                .output
                .bytes()
                .rev()
                .take(self.pending)
                .take_while(|b| *b == b'\n')
                .count();
            for _ in count..self.pending {
                self.output.push('\n');
            }
        }
        self.pending = 0;
        self.output.push_str(text);
    }
    fn visit(&mut self, node: Child<'_>) {
        if let Some(value) = node.value().as_text() {
            self.push(value);
            return;
        }
        let Some(el) = node.value().as_element() else {
            return;
        };
        let tag = el.name();
        match tag {
            "br" => self.push("\n"),
            "hr" => self.boundary(2),
            "img" => {
                let alt = el.attr("alt").unwrap_or_default();
                self.push(alt);
                if let Some(url) = el.attr("src").and_then(link) {
                    if trim(alt).is_empty() {
                        self.push(&url);
                    } else {
                        self.push(&format!(" ({url})"));
                    }
                }
            }
            "a" => {
                let mut label = Lines::default();
                for c in node.children() {
                    label.visit(c);
                }
                self.push(&label.output);
                self.boundary(label.pending);
                let text = trim(&label.output);
                if !text.is_empty()
                    && let Some(url) = el.attr("href").and_then(link)
                    && link(text).as_deref() != Some(&url)
                {
                    self.push(&format!(" ({url})"));
                }
            }
            _ => {
                let n = if tag == "li" {
                    1
                } else if block(tag) {
                    2
                } else {
                    0
                };
                self.boundary(n);
                for c in node.children() {
                    self.visit(c);
                }
                self.boundary(n);
            }
        }
    }
}

/// Project rich text to the plain description used for comparison.
/// This is a lossy projection. Keep the original document for editing.
pub fn plain_text(s: &str) -> Result<String, &'static str> {
    let (tree, _) = parsed(&canonical(s)?)?;
    let mut text = Lines::default();
    for c in tree.root_element().children() {
        text.visit(c);
    }
    Ok(trim(&text.output.replace("\r\n", "\n").replace('\r', "\n")).into())
}
