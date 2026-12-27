//! Read one synthetic comparison request per line.
use serde::Deserialize;
use std::io::{self, BufRead};
use ubeeq_integration_health::{Connection, Utc};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    account: Connection,
    now_ms: f64,
    expiry_warning_window_ms: f64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let row: Sample = serde_json::from_str(&line?)?;
        let result = row
            .account
            .project(row.now_ms, row.expiry_warning_window_ms, &Utc)?;
        println!("{}", serde_json::to_string(&result)?);
    }
    Ok(())
}
