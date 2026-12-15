//! Local comparison driver. Reconstruct synthetic boundary cases from small
//! requests so large media never needs to enter the test fixture.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_content_credentials::{MAX_INSPECTED_BYTES, inspect};
fn main() {
    let input: Vec<Value> = serde_json::from_reader(io::stdin().take(4 * 1024 * 1024)).unwrap();
    let mut results = Vec::new();
    for case in input {
        let offset = case["offset"].as_u64().unwrap() as usize;
        assert!(offset <= MAX_INSPECTED_BYTES + 1);
        let mut bytes = vec![0; offset];
        bytes.extend(serde_json::from_value::<Vec<u8>>(case["bytes"].clone()).unwrap());
        let result = inspect(&bytes, case["at"].as_str().unwrap());
        results.push(json!({"id":case["id"],"result":result}));
    }
    println!("{}", serde_json::to_string(&results).unwrap());
}
