//! Offline comparison with the integration package's tier/benefit selector.
use serde_json::Value;
use std::io::{self, BufRead};
use ubeeq_membership_access::matches_selection;

fn main() {
    for line in io::stdin().lock().lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        println!(
            "{}",
            matches_selection(
                row["active"].as_bool().unwrap(),
                row["safetyHold"].as_bool().unwrap(),
                row["selectorIds"].as_array().unwrap(),
                row["verified"].as_array().unwrap()
            )
        );
    }
}
