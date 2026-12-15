//! Local differential driver. The library itself has no Node dependency.
use serde_json::{Value, json};
use ubeeq_profile_content::*;

fn evaluate(request: &Value) -> Value {
    let limit = request["limit"].as_u64().map(|n| n as usize);
    match request["op"].as_str().unwrap() {
        "markup" => {
            let text = request["value"].as_str().unwrap();
            json!([
                sanitize_limited_rich_text(text, limit.unwrap()),
                limited_rich_text_to_plain_text(text)
            ])
        }
        "slug" => {
            let policy = SlugPolicy::new(limit, "no-label").unwrap();
            let values = request["history"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str);
            let candidate = request["value"].as_str().unwrap();
            json!([
                policy.normalize(candidate),
                normalize_slug_history(values.clone(), |s| policy.normalize(s)),
                matches_content_slug("primary", values, candidate, |s| policy.normalize(s))
            ])
        }
        "links" => {
            let policy = ProfileLinkPolicy {
                allow_custom: request["custom"].as_bool().unwrap(),
                domains_by_label: &[
                    ("Gallery", &["example.org", "gallery.example"]),
                    ("News", &["news.example"]),
                ],
                max_links: limit,
            };
            json!(normalize_profile_external_links(&request["value"], policy))
        }
        _ => panic!("Unknown contract fixture"),
    }
}

fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let result: Vec<Value> = cases.iter().map(evaluate).collect();
    serde_json::to_writer(std::io::stdout().lock(), &result).unwrap();
}
