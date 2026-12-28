use super::{Error, trimmed};
use serde_json::Value;
use url::Url;

const MAX_INPUT: usize = 1_048_576;

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn href(value: &str) -> Option<String> {
    if value.starts_with('#') {
        return Some(escape(value));
    }
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https" | "mailto")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| escape(url.as_str()))
}

#[derive(Default)]
struct Renderer {
    out: String,
    visited: usize,
    units: usize,
}

fn unsupported<T>() -> Result<T, Error> {
    Err(Error::UnsupportedFormat)
}

impl Renderer {
    fn push(&mut self, text: &str) -> Result<(), Error> {
        self.units += text.encode_utf16().count();
        if self.units > 2 * MAX_INPUT {
            return Err(Error::Budget);
        }
        self.out.push_str(text);
        Ok(())
    }

    fn visit(&mut self, depth: usize) -> Result<(), Error> {
        self.visited += 1;
        if self.visited > 50_000 || depth > 128 {
            return Err(Error::Budget);
        }
        Ok(())
    }

    fn marked(&mut self, node: &Value, depth: usize) -> Result<(), Error> {
        if node.get("content").is_some() {
            return unsupported();
        }
        let original = node["text"].as_str().ok_or(Error::UnsupportedFormat)?;
        let mut closing = Vec::new();
        if let Some(marks) = node.get("marks") {
            // The last mark in the editor wraps the others. Stream tags
            // instead of repeatedly copying long text into nested strings.
            for mark in marks
                .as_array()
                .ok_or(Error::UnsupportedFormat)?
                .iter()
                .rev()
            {
                self.visit(depth + 1)?;
                let (open, close) = match mark["type"].as_str() {
                    Some("bold") => ("<strong>", "</strong>"),
                    Some("italic") => ("<em>", "</em>"),
                    Some("strike") => ("<s>", "</s>"),
                    Some("underline") => ("<u>", "</u>"),
                    Some("code") => ("<code>", "</code>"),
                    Some("link") => {
                        let target = mark["attrs"]["href"]
                            .as_str()
                            .ok_or(Error::UnsupportedFormat)?;
                        let Some(target) = href(target) else {
                            continue;
                        };
                        self.push(&format!("<a href=\"{target}\">"))?;
                        closing.push("</a>");
                        continue;
                    }
                    _ => return unsupported(),
                };
                self.push(open)?;
                closing.push(close);
            }
        }
        self.push(&escape(original))?;
        for close in closing.into_iter().rev() {
            self.push(close)?;
        }
        Ok(())
    }

    fn node(&mut self, node: &Value, depth: usize) -> Result<(), Error> {
        self.visit(depth)?;
        let kind = node["type"].as_str().ok_or(Error::UnsupportedFormat)?;
        if kind == "text" {
            return self.marked(node, depth);
        }
        if node.get("marks").is_some() {
            return unsupported();
        }
        let children: &[Value] = match node.get("content") {
            Some(values) => values.as_array().ok_or(Error::UnsupportedFormat)?,
            None => &[],
        };
        let (open, close) = match kind {
            "doc" if depth == 1 => ("", ""),
            "hardBreak" if children.is_empty() => ("<br>", ""),
            "horizontalRule" if children.is_empty() => ("<hr>", ""),
            "heading" => match node["attrs"]["level"].as_f64() {
                Some(1.0) => ("<h1>", "</h1>"),
                Some(2.0) => ("<h2>", "</h2>"),
                Some(3.0) => ("<h3>", "</h3>"),
                Some(4.0) => ("<h4>", "</h4>"),
                Some(5.0) => ("<h5>", "</h5>"),
                Some(6.0) => ("<h6>", "</h6>"),
                _ => return unsupported(),
            },
            "paragraph" => ("<p>", "</p>"),
            "blockquote" => ("<blockquote>", "</blockquote>"),
            "bulletList" => ("<ul>", "</ul>"),
            "orderedList" => ("<ol>", "</ol>"),
            "listItem" => ("<li>", "</li>"),
            "codeBlock" => ("<pre><code>", "</code></pre>"),
            _ => return unsupported(),
        };
        self.push(open)?;
        for child in children {
            self.node(child, depth + 1)?;
        }
        self.push(close)
    }
}

/// Convert a declared TipTap description to the markup used for comparison.
/// Existing HTML stays unchanged and must still be sanitized before display.
/// A document in an unknown format is never interpreted as plain text.
pub fn read_description(markup: &str, format: Option<&str>) -> Result<String, Error> {
    if markup.encode_utf16().count() > MAX_INPUT {
        return Err(Error::Budget);
    }
    let stripped = trimmed(markup);
    if stripped.is_empty() {
        return Ok(String::new());
    }
    match format {
        None | Some("" | "legacy" | "html" | "daeditor") => {
            if stripped.starts_with('{')
                && let Ok(obj) = serde_json::from_str::<Value>(markup)
                && (obj.get("document").is_some() || obj.get("blocks").is_some())
            {
                return unsupported();
            }
            Ok(markup.to_owned())
        }
        Some("tiptap") => {
            let envelope: Value = serde_json::from_str(markup).map_err(|_| Error::InvalidData)?;
            let doc = &envelope["document"];
            if envelope["version"].as_f64() != Some(1.0) || doc["type"] != "doc" {
                return unsupported();
            }
            let mut renderer = Renderer::default();
            renderer.node(doc, 1)?;
            Ok(renderer.out)
        }
        _ => unsupported(),
    }
}
