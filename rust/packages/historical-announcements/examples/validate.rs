//! Consume one synthetic JSON fixture per line, print only the decision.
use std::io::{self, BufRead};
use ubeeq_historical_announcements::validate_snapshot;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for row in io::stdin().lock().lines() {
        let input = serde_json::from_str(&row?)?;
        println!(
            "{}",
            validate_snapshot(&input)
                .err()
                .map(|error| error.message())
                .unwrap_or("accepted")
        );
    }
    Ok(())
}
