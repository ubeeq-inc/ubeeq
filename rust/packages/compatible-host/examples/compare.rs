//! Local test stream for scripts/verify-compatible-host-rust-parity.mjs.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_compatible_host::{Error, Exposure, Host, Position, Settings};

fn check(input: Value) -> Result<Value, Error> {
    let text = |k: &str| input[k].as_str();
    let exposure = if input["local"] == true {
        Exposure::LocalDevelopment
    } else {
        Exposure::PublicHttps
    };
    let Some(host) = Host::configure(
        "sample",
        Settings {
            instance_id: text("instance"),
            origin: text("origin"),
            authorization_endpoint: text("endpoint"),
        },
        exposure,
    )?
    else {
        return Ok(Value::Null);
    };
    if !input["work"].is_object() {
        return Ok(host.discovery().clone());
    }
    let target = host.target("tenant", "actor", "space")?;
    let page = target.request(text("limit"), text("cursor"))?;
    let next = Position::new("item#2", "2026-01-02T03:04:05.000Z")?;
    Ok(json!({
        "target":target.capabilities(),"limit":page.limit(),"after":page.after().map(Position::sort_key),
        "page":page.project(std::slice::from_ref(&input["work"]), Some(&next))?
    }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let result =
            check(serde_json::from_str(&line?)?).unwrap_or_else(|_| json!({"rejected":true}));
        println!("{result}");
    }
    Ok(())
}
