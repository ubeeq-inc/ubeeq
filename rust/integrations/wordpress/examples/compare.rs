//! Fixture bridge for the local TypeScript contract comparison.
use serde_json::{Value, json};
use ubeeq_wordpress_contracts::{capabilities, differences, post_snapshot};

fn main() -> Result<(), serde_json::Error> {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock())?;
    let replies: Vec<_> = cases
        .iter()
        .map(|c| {
            let local = post_snapshot(&c["local"]);
            let remote = post_snapshot(&c["remote"]);
            json!({"capabilities":capabilities(&c["user"],&c["routes"]),
          "local":local, "remote":remote,
          "changes":differences(&local,&remote)})
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &replies)
}
