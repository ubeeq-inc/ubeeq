//! Local fixture driver. No connection state or remote access.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_bunny::{Player, cdn_url, storage_path, stream_url};

fn example(input: &Value) -> Value {
    let a = input[1].as_str().unwrap();
    let b = input[2].as_str().unwrap_or_default();
    let result = match input[0].as_str().unwrap() {
        "storage" => storage_path(a, input[2].as_bool().unwrap()),
        "cdn" => cdn_url(a, b),
        "play" => stream_url(a, b, Player::Play),
        "embed" => stream_url(a, b, Player::Embed),
        _ => panic!("unknown fixture"),
    };
    match result {
        Ok(result) => json!({"value":result}),
        Err(err) => json!({"error":err.to_string()}),
    }
}
fn main() {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let data: Vec<Value> = serde_json::from_str(&input).unwrap();
    println!("{}", json!(data.iter().map(example).collect::<Vec<_>>()));
}
