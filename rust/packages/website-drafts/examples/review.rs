//! Local comparison with WebsitePublishingService. The example reads only
//! fixture metadata. Never use this bridge as a network request handler.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_website_drafts::{
    Scope,
    review::{Destination, Review},
};
fn main() {
    for input in io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&input.unwrap()).unwrap();
        let review = Review {
            scope: Scope {
                workspace_id: "workspace",
                website_id: "site",
                expected_revision: 1,
            },
            actor_id: "actor",
            plan_id: v["id"].as_str().unwrap(),
            now: time::OffsetDateTime::from_unix_timestamp_nanos(
                i128::from(v["now"].as_i64().unwrap()) * 1_000_000,
            )
            .unwrap(),
            policy_revision: v["policy"].as_str().unwrap(),
            limits: &v["limits"],
            binding: v.get("binding"),
        };
        let targets: Vec<_> = v["destinations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| Destination {
                target: &d["target"],
                connection: d.get("connection"),
            })
            .collect();
        let sizes = serde_json::from_value(v["sizes"].clone()).unwrap();
        let result = review
            .plan(&v["current"], &v["snapshot"], &sizes, &targets)
            .unwrap_or_else(|e| json!({"error":e.0}));
        println!("{result}");
    }
}
