//! Offline comparison with normalized synthetic posts from the packages.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_announcement_imports::{
    Discovery, Scope, Sources, Utc,
    preview::{Page, Response, Scan},
};

fn check(case: &Value) -> Option<Value> {
    let request = Discovery {
        tenant_id: "tenant".into(),
        creator_id: "creator".into(),
        actor_id: "actor".into(),
        provider: serde_json::from_value(case["source"]["provider"].clone()).ok()?,
        connection_id: "connection".into(),
        cell_id: "cell".into(),
        authorization_revision: "current".into(),
    };
    let sources = request
        .verify(Sources {
            request: request.clone(),
            items: vec![serde_json::from_value(case["source"].clone()).ok()?],
        })
        .ok()?;
    let scope = Scope::validate(&case["scope"], &Utc).ok()?;
    let scan = Scan::new(&sources, scope, None).ok()?;
    let response = Response {
        request: scan.request()?.clone(),
        page: Page {
            posts: vec![case["post"].clone().try_into().ok()?],
            cursor: None,
            post_cursors: None,
        },
    };
    let preview = scan.accept(response, 1, &Utc).ok()?.finish(&sources).ok()?;
    let one = preview.candidates.first()?;
    Some(json!({"key":one.key,"remote":one.remote,"reason":one.reason}))
}
fn main() {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&input).unwrap();
    println!("{}", json!(cases.iter().map(check).collect::<Vec<_>>()));
}
