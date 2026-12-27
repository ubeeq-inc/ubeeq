//! Line-oriented adapter for the synthetic core comparison fixtures.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_website_routes::*;

fn compare(input: &Value) -> Result<Value, WebsiteError> {
    let arg = &input["value"];
    let site = &input["site"];
    let text = || arg.as_str().expect("string fixture");
    Ok(match input["op"].as_str().expect("operation") {
        "path" => json!(website_path(text())?),
        "url" => json!(website_external_url(text(), input["contact"] == true)?),
        "origins" => json!(website_embedding_origins(arg)?),
        "ancestors" => json!(website_frame_ancestors(arg)?),
        "embed" => json!(website_embed_code(site, text())?),
        "gallery" => json!(website_named_gallery_path(site, arg)?),
        "resolve" => resolve_website_gallery(
            site,
            arg,
            input["mappings"].as_array().expect("mapping fixtures"),
        )?,
        "history" => json!(website_historical_redirects(
            site,
            input.get("previous"),
            input["published"].as_array().expect("published websites")
        )?),
        "routes" => json!(website_routes(site)?.into_iter().collect::<Vec<_>>()),
        _ => panic!("Unknown comparison operation"),
    })
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line?)?;
        let row = match compare(&input) {
            Ok(value) => json!({"value":value}),
            Err(e) => json!({"code":e.code,"message":e.message}),
        };
        println!("{row}");
    }
    Ok(())
}
