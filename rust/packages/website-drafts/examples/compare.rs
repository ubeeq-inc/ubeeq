//! JSON-lines bridge for the local comparison with the original editor.
use serde_json::Value;
use std::io::{self, BufRead};
use ubeeq_website_drafts::{Scope, append_empty_gallery};

fn main() {
    for input in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&input.unwrap()).unwrap();
        let scope = Scope {
            workspace_id: request["workspaceId"].as_str().unwrap(),
            website_id: request["websiteId"].as_str().unwrap(),
            expected_revision: request["expectedRevision"].as_u64().unwrap(),
        };
        match append_empty_gallery(
            scope,
            &request["current"],
            &request["gallery"],
            request["published"].as_array().unwrap(),
        ) {
            Ok(draft) => println!("{draft}"),
            Err(_) => println!("null"),
        }
    }
}
