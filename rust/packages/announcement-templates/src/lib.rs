//! Deterministic announcement rendering from authorized, confirmed evidence.
//! This crate does not fetch links, evaluate access policy or publish content.
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
mod links;
mod validate;
use Error::*;
pub use links::durable_url;
pub use validate::{template as validate_template, variables as validate_text};
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    InvalidInput,
    LinkNotReady,
    ReviewRequired,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            InvalidInput => "INVALID_INPUT",
            LinkNotReady => "LINK_NOT_READY",
            ReviewRequired => "REVIEW_REQUIRED",
        }
    }
}
type Result<T> = std::result::Result<T, Error>;
const FIELDS: [&str; 9] = [
    "text", "title", "label", "caption", "quote", "author", "url", "alt", "question",
];
const ARRAYS: [&str; 2] = ["items", "answers"];
const COUNTS: [&str; 2] = ["release.newWorkCount", "release.totalPublishedWorkCount"];
static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{([^{}]+)\}\}").unwrap());
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or(InvalidInput)
}
fn list(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(InvalidInput)
}
fn len(v: &str) -> usize {
    v.encode_utf16().count()
}
fn integer(v: &Value) -> Option<u64> {
    v.as_f64()
        .filter(|n| (0.0..=9007199254740991.0).contains(n) && n.fract() == 0.0)
        .map(|n| n as u64)
}
fn platform(s: &str) -> &str {
    ["discord", "deviantart"]
        .into_iter()
        .find(|p| s.starts_with(p))
        .unwrap_or(s)
}
// ECMAScript enumerates array-index properties first, then insertion order.
fn entries(map: &serde_json::Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut items: Vec<_> = map.iter().collect();
    items.sort_by_key(|(id, _)| {
        id.parse::<u32>()
            .ok()
            .filter(|i| i.to_string() == **id)
            .unwrap_or(u32::MAX)
    });
    items
}

fn customize<'a>(source: &'a [Value], patch: &'a Value) -> Result<Vec<Value>> {
    let edits = &patch["blockOverrides"];
    let mut order = vec![];
    let mut by_id = HashMap::new();
    if let Some(ids) = patch.get("order") {
        for id in list(ids)? {
            order.push(text(id)?);
        }
    }
    for b in source {
        let id = text(&b["id"])?;
        let selected = edits.get(id).unwrap_or(b);
        if !selected.is_null() {
            by_id.insert(id, selected);
            order.push(id);
        }
    }
    if let Some(map) = edits.as_object() {
        for (id, b) in entries(map) {
            if !b.is_null() {
                by_id.insert(id, b);
                order.push(id);
            }
        }
    }
    Ok(order
        .into_iter()
        .filter_map(|id| by_id.remove(id).cloned())
        .collect())
}
struct Context<'a> {
    values: Value,
    links: &'a Value,
    shared: bool,
}
impl Context<'_> {
    fn replace(&self, s: &str) -> Result<String> {
        let mut out = String::new();
        let mut offset = 0;
        for cap in VAR.captures_iter(s) {
            let m = cap.get(0).ok_or(InvalidInput)?;
            out.push_str(&s[offset..m.start()]);
            let name = &cap[1];
            if COUNTS.contains(&name) && !self.shared {
                return Err(ReviewRequired);
            }
            let value = &self.values[name];
            if COUNTS.contains(&name) && integer(value).is_none() {
                return Err(InvalidInput);
            }
            if let Some(raw) = value.as_str() {
                if name == "primaryLink.url" && !durable_url(raw) {
                    return Err(LinkNotReady);
                }
                out.push_str(raw);
            } else if let Some(n) = value.as_f64() {
                if name == "primaryLink.url" {
                    return Err(LinkNotReady);
                }
                out.push_str(ryu_js::Buffer::new().format(n));
            } else {
                return Err(InvalidInput);
            }
            offset = m.end();
        }
        out.push_str(&s[offset..]);
        Ok(out)
    }
    fn visit(&self, blocks: &[Value], ids: &mut HashSet<String>) -> Result<Vec<Value>> {
        let mut rendered = vec![];
        for b in blocks {
            if b.get("linkGroup").is_some() {
                rendered.extend(links::expand(self, b, ids)?);
                continue;
            }
            let mut next = b.clone();
            for key in FIELDS {
                if let Some(s) = b[key].as_str() {
                    next[key] = Value::String(self.replace(s)?);
                }
            }
            for key in ARRAYS {
                if let Some(values) = b.get(key) {
                    next[key] = Value::Array(
                        list(values)?
                            .iter()
                            .map(|v| self.replace(text(v)?).map(Value::String))
                            .collect::<Result<_>>()?,
                    );
                }
            }
            if let Some(url) = next.get("url")
                && !durable_url(text(url)?)
            {
                return Err(LinkNotReady);
            }
            if let Some(children) = b.get("children") {
                next["children"] = Value::Array(self.visit(list(children)?, ids)?);
            }
            rendered.push(next);
        }
        Ok(rendered)
    }
}

/// Merge presentation in shared, platform, then destination order.
pub fn presentation(t: &Value, provider: Option<&str>, destination: Option<&str>) -> Result<Value> {
    validate::template(t)?;
    let mut result = serde_json::Map::new();
    for layer in [
        Some(t),
        provider
            .filter(|s| !s.is_empty())
            .and_then(|p| t["platformCustomizations"].get(platform(p))),
        destination
            .filter(|s| !s.is_empty())
            .and_then(|d| t["destinationCustomizations"].get(d)),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(settings) = layer["presentation"].as_object() {
            result.extend(settings.clone());
        }
    }
    Ok(Value::Object(result))
}

fn selected(t: &Value, provider: Option<&str>, destination: Option<&str>) -> Result<Vec<Value>> {
    let plat = provider.filter(|s| !s.is_empty()).map(platform);
    let key = destination.filter(|s| !s.is_empty());
    let patch =
        |name: &str, key: Option<&str>| key.and_then(|k| t[name].get(k)).unwrap_or(&Value::Null);
    let base = customize(list(&t["blocks"])?, patch("platformCustomizations", plat))?;
    let blocks = customize(
        patch("destinationOverrides", key)
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&base),
        patch("destinationCustomizations", key),
    )?;
    Ok(blocks)
}

/// Select the effective message before substitution, for release dependency checks.
pub fn blocks(t: &Value, provider: Option<&str>, destination: Option<&str>) -> Result<Vec<Value>> {
    validate::template(t)?;
    selected(t, provider, destination)
}

/// Enumerate link declarations across all variants, including unused customizations.
/// For publication readiness inspect only the selected blocks for each destination.
pub fn template_links(t: &Value) -> Result<Vec<Value>> {
    validate::template(t)?;
    fn collect(block: &Value, output: &mut Vec<Value>) {
        if let Some(links) = block["linkGroup"]["links"].as_array() {
            output.extend_from_slice(links);
        }
        if let Some(children) = block["children"].as_array() {
            for b in children {
                collect(b, output);
            }
        }
    }
    let mut output = vec![];
    for b in list(&t["blocks"])? {
        collect(b, &mut output);
    }
    if let Some(map) = t["destinationOverrides"].as_object() {
        for (_, items) in entries(map) {
            for b in list(items)? {
                collect(b, &mut output);
            }
        }
    }
    for layer in ["platformCustomizations", "destinationCustomizations"] {
        if let Some(map) = t[layer].as_object() {
            for (_, patch) in entries(map) {
                if let Some(edits) = patch["blockOverrides"].as_object() {
                    for (_, b) in entries(edits).into_iter().filter(|(_, b)| !b.is_null()) {
                        collect(b, &mut output);
                    }
                }
            }
        }
    }
    Ok(output)
}

/// Render the same JSON input as the core renderAnnouncementTemplate API.
pub fn render(input: &Value) -> Result<Vec<Value>> {
    let t = &input["template"];
    validate::template(t)?;
    let mut values = input["values"].clone();
    if !values.is_object() {
        return Err(InvalidInput);
    }
    values["series.name"] = t["fields"]["seriesName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| json!(s))
        .or_else(|| {
            values
                .get("series.name")
                .filter(|v| {
                    v.as_str().is_some_and(|s| !s.is_empty())
                        || v.as_f64().is_some_and(|n| n != 0.0)
                })
                .cloned()
        })
        .unwrap_or_else(|| values["creator.name"].clone());
    values["release.label"] = t["fields"]
        .get("eventLabel")
        .or_else(|| values.get("release.label").filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or_else(|| {
            if values["release.kind"] == "additions" {
                json!("UPDATE")
            } else {
                json!("NEW")
            }
        });
    let ctx = Context {
        values,
        links: &input["links"],
        shared: input["sharedCountsAvailable"] != false,
    };
    let blocks = selected(
        t,
        input["platform"].as_str(),
        input["destinationKey"].as_str(),
    )?;
    let mut ids = HashSet::new();
    validate::reserve(&blocks, &mut ids, 0)?;
    let rendered = ctx.visit(&blocks, &mut ids)?;
    validate::reserve(&rendered, &mut HashSet::new(), 0)?;
    Ok(rendered)
}

/// Render a caption or accessible media description without additional template fields.
pub fn render_text(s: &str, values: &Value) -> Result<String> {
    let blocks = render(
        &json!({"template":{"blocks":[{"id":"template-text","type":"paragraph","text":s}]},"values":values}),
    )?;
    Ok(text(&blocks[0]["text"])?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendered_values_are_not_evaluated_again() {
        assert_eq!(
            render_text(
                "{{series.name}} {{release.label}}",
                &json!({"creator.name":"{{x}}","release.kind":"additions"})
            ),
            Ok("{{x}} UPDATE".into())
        );
        assert_eq!(
            render_text(
                "{{release.newWorkCount}}",
                &json!({"release.newWorkCount":-1})
            ),
            Err(InvalidInput)
        );
    }
    #[test]
    fn nested_secrets_are_never_published() {
        assert!(durable_url("https://example.test/?page=2"));
        assert!(!durable_url(
            "https://example.test/?redirect=https%3A%2F%2Fexample.test%2F%3Ftoken%3Dx"
        ));
        assert!(!durable_url("https://example.test/#session%3Dx"));
    }
    #[test]
    fn invalid_inactive_overrides_still_fail() {
        let input = json!({"template":{"blocks":[],"destinationOverrides":{"unused":[{"id":"b","html":"{{creator.name}}"}]}},"values":{}});
        assert_eq!(render(&input), Err(InvalidInput));
    }
}
