use super::*;
use percent_encoding::percent_decode_str;
use url::Url;

static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:amp;)*(?:access[_-]?token|refresh[_-]?token|token|authorization|auth|password|passwd|secret|client[_-]?secret|api[_-]?key|key|signature|sig|policy|key-pair-id|session(?:id|[_-]id)?|oauth.*|x-amz-.*|x-goog-.*|jwt|credential|code)$").unwrap()
});
static FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:access[_-]?token|refresh[_-]?token|token|secret|authorization|password|signature|session)=").unwrap()
});
static BAD_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("%(?:$|[^0-9A-Fa-f]|[0-9A-Fa-f](?:$|[^0-9A-Fa-f]))").unwrap());

/// Check the complete URL. Never silently remove a signature or expose a nested token.
pub fn durable_url(raw: &str) -> bool {
    len(raw) <= 16384 && checked(raw, 0).is_some()
}

fn checked(raw: &str, depth: u8) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || len(url.as_str()) > 16384
    {
        return None;
    }
    let discord = url
        .host_str()
        .is_some_and(|host| host.ends_with("discordapp.com") || host.ends_with("discordapp.net"));
    let mut nested = false;
    let mut keys = HashSet::new();
    let mut repeated = HashSet::new();
    let mut nested_keys = HashSet::new();
    for (key, val) in url.query_pairs() {
        if !keys.insert(key.clone()) {
            repeated.insert(key.clone());
        }
        let mut name = key.as_ref();
        while name
            .get(..4)
            .is_some_and(|s| s.eq_ignore_ascii_case("amp;"))
        {
            name = &name[4..];
        }
        if len(&key) > 200
            || len(&val) > 8192
            || SECRET.is_match(&key)
            || (discord && matches!(name, "ex" | "is" | "hm"))
        {
            return None;
        }
        if val
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
            || val
                .get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        {
            if depth >= 4 || checked(&val, depth + 1)?.as_str() != val {
                return None;
            }
            nested = true;
            nested_keys.insert(key);
        }
    }
    // URLSearchParams.set serializes the entire query and collapses duplicate keys.
    if nested
        && (!nested_keys.is_disjoint(&repeated)
            || url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(url.query_pairs())
                .finish()
                != url.query()?)
    {
        return None;
    }
    if let Some(fragment) = url.fragment()
        && (BAD_ESCAPE.is_match(fragment)
            || FRAGMENT.is_match(&percent_decode_str(fragment).decode_utf8().ok()?))
    {
        return None;
    }
    Some(url)
}

fn allocate(used: &mut HashSet<String>, base: String) -> String {
    let mut id = base.clone();
    let mut n = 2;
    while !used.insert(id.clone()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

pub(super) fn expand(
    ctx: &Context,
    block: &Value,
    used: &mut HashSet<String>,
) -> Result<Vec<Value>> {
    let group = &block["linkGroup"];
    let id = text(&block["id"])?;
    let title = text(&group["heading"])?;
    let heading = (!title.is_empty()).then(|| allocate(used, format!("{id}-heading")));
    let mut output = Vec::new();
    for link in list(&group["links"])? {
        let source = &link["source"];
        let fallback = json!({"url":ctx.values["primaryLink.url"]});
        let resolved = match text(&source["kind"])? {
            "url" => source,
            "primary"
                if ctx.links["primary"].is_null() && ctx.values["primaryLink.url"].is_string() =>
            {
                &fallback
            }
            "primary" => &ctx.links["primary"],
            "publication" => {
                &ctx.links[json!([
                    "publication",
                    source["collectionId"].as_str().unwrap_or(""),
                    source["destinationKey"]
                ])
                .to_string()]
            }
            _ => return Err(InvalidInput),
        };
        let optional = link["required"] == false;
        if resolved.is_null() && optional {
            continue;
        }
        if !resolved["url"].as_str().is_some_and(durable_url) {
            return Err(LinkNotReady);
        }
        let mut label = ctx.replace(text(&link["label"])?)?;
        if link["showCount"] == true {
            let count = integer(&resolved["publishedWorkCount"]);
            let collections = resolved.get("publishedCollectionCount").map(integer);
            if count.is_none() || collections == Some(None) {
                if optional {
                    continue;
                }
                return Err(LinkNotReady);
            }
            label.push_str(" (");
            if let Some(Some(n)) = collections {
                label.push_str(&format!("{n} galleries, "));
            }
            label.push_str(&count.ok_or(LinkNotReady)?.to_string());
            if let Some(unit) = link["countUnit"].as_str().filter(|u| !u.is_empty()) {
                label.push(' ');
                label.push_str(&ctx.replace(unit)?);
            }
            label.push(')');
        }
        output.push(json!({"id":allocate(used,format!("{id}-{}",text(&link["id"])?)),"type":"link","label":label,"url":resolved["url"],"groupId":id,"linkAppearance":link["appearance"].as_str().unwrap_or("url")}));
    }
    if !output.is_empty()
        && let Some(heading) = heading
    {
        output.insert(
            0,
            json!({"id":heading,"type":"heading","level":2,"text":ctx.replace(title)?}),
        );
    }
    Ok(output)
}
