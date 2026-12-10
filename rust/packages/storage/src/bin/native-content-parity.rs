//! Loopback-only real TLS transport qualification. No live URL is accepted.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_storage::{NativeHttps, Scope, write_https};
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let c: Value = serde_json::from_str(&input)?;
    let url = reqwest::Url::parse(
        c["upload"]["parts"][0]["url"]
            .as_str()
            .ok_or("fixture URL required")?,
    )?;
    if url.scheme() != "https" || url.host_str() != Some("127.0.0.1") || url.port().is_none() {
        return Err("Explicit TLS loopback fixture required".into());
    }
    let pem = std::fs::read(c["certificate"].as_str().ok_or("fixture CA required")?)?;
    let transport = NativeHttps::with_additional_roots(&[&pem]).map_err(|e| e.to_string())?;
    let result = write_https(
        &transport,
        &c["upload"],
        &Scope {
            cell_id: "cell",
            creator_id: "creator",
        },
        serde_json::from_value(c["body"].clone())?,
        || Ok(()),
    )
    .await;
    println!("{}", json!({"ok":result.is_ok()}));
    Ok(())
}
