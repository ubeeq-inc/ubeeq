//! Local WordPress REST observations. Capability flags describe a response.
//! They confer no authority to read, upload or change content.
pub mod site;

use serde_json::{Value, json};

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Object(_) | Value::Array(_) => true,
    }
}

fn supports(route: &Value, method: &str) -> bool {
    let has = |entry: &Value| {
        entry["methods"]
            .as_array()
            .is_some_and(|methods| methods.iter().any(|v| v == method))
    };
    has(route)
        || route["endpoints"]
            .as_array()
            .is_some_and(|list| list.iter().any(has))
}

/// Project the public capability profile from the authenticated user's
/// declared rights and the route catalogue for that installation.
pub fn capabilities(user: &Value, routes: &Value) -> Value {
    let right = |name: &str| truthy(&user["capabilities"][name]);
    let can = |path: &str, method: &str| supports(&routes[path], method);
    let media = can("/wp/v2/media", "POST");
    json!({
        "postsRead":can("/wp/v2/posts","GET"),
        "postsWrite":can("/wp/v2/posts","POST")&&right("edit_posts"),
        "pagesRead":can("/wp/v2/pages","GET"),
        "pagesWrite":can("/wp/v2/pages","POST")&&right("edit_pages"),
        "mediaUpload":media&&right("upload_files"),
        "categoriesWrite":can("/wp/v2/categories","POST")&&right("manage_categories"),
        "tagsWrite":can("/wp/v2/tags","POST")&&right("manage_categories"),
        "schedule":right("publish_posts"),
        "authorAssignment":right("edit_others_posts"),
        "featuredMedia":media,
        "blockFormat":true,
        "classicHtmlFormat":true,
        "webhookAdapter":false
    })
}

fn rendered(value: &Value) -> &str {
    value
        .as_str()
        .or_else(|| value["raw"].as_str())
        .or_else(|| value["rendered"].as_str())
        .unwrap_or_default()
}

fn stringify(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Object(_) => "[object Object]".into(),
        Value::Array(array) => array.iter().map(stringify).collect::<Vec<_>>().join(","),
        Value::String(s) => s.clone(),
        Value::Number(n) => ryu_js::Buffer::new()
            .format_finite(n.as_f64().expect("JSON number"))
            .to_owned(),
        Value::Bool(b) => b.to_string(),
    }
}

fn string_or_empty(value: &Value) -> String {
    if truthy(value) {
        stringify(value)
    } else {
        String::new()
    }
}

fn integer(value: &Value) -> Option<Value> {
    let n = value.as_f64().filter(|v| v.fract() == 0.0)?;
    // Normalize 1 and 1.0 to the same JS integer, including signed zero.
    serde_json::from_str(ryu_js::Buffer::new().format_finite(n)).ok()
}

fn identifiers(value: &Value) -> Vec<Value> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(integer)
        .collect()
}

/// Normalize the editable subset of a REST post or page. Prefer raw text
/// even when empty. Category/tag order and repetitions are significant.
pub fn post_snapshot(post: &Value) -> Value {
    let gmt = &post["date_gmt"];
    let mut value = json!({
        "title":rendered(&post["title"]),
        "slug":string_or_empty(&post["slug"]),
        "excerpt":rendered(&post["excerpt"]),
        "content":rendered(&post["content"]),
        "status":string_or_empty(&post["status"]),
        "date":string_or_empty(if truthy(gmt){gmt}else{&post["date"]}),
    });
    if let Some(author) = integer(&post["author"]) {
        value["author"] = author;
    }
    value["categories"] = Value::Array(identifiers(&post["categories"]));
    value["tags"] = Value::Array(identifiers(&post["tags"]));
    if let Some(id) =
        integer(&post["featured_media"]).filter(|id| id.as_f64().is_some_and(|n| n > 0.0))
    {
        value["featuredMediaId"] = id;
    }
    value
}

/// Compare two normalized snapshots in the provider's fixed field order.
/// A missing author or featured-media value remains absent on that side.
pub fn differences(local: &Value, remote: &Value) -> Vec<Value> {
    const FIELDS: [&str; 10] = [
        "title",
        "slug",
        "excerpt",
        "content",
        "status",
        "date",
        "author",
        "categories",
        "tags",
        "featuredMediaId",
    ];
    FIELDS
        .into_iter()
        .filter_map(|field| {
            let left = local.get(field);
            let right = remote.get(field);
            if left == right {
                return None;
            }
            let mut item = json!({"field":field});
            if let Some(side) = left {
                item["local"] = side.clone();
            }
            if let Some(side) = right {
                item["remote"] = side.clone();
            }
            Some(item)
        })
        .collect()
}
