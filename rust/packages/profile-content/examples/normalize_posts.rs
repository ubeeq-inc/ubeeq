//! Local fixtures only. This is not an HTTP or worker entry point.
use serde_json::{Value, json};
use std::{io::stdin, process::ExitCode};
use ubeeq_profile_content::posts::{
    parse_authored_post_blocks, parse_stored_post_blocks, parse_stored_post_media_references,
};

fn main() -> ExitCode {
    let Ok(Value::Array(cases)) = serde_json::from_reader(stdin().lock()) else {
        return ExitCode::FAILURE;
    };
    let output: Vec<_> = cases.iter().map(|case| {
        let parse = if case["unbounded"] == true {
            parse_authored_post_blocks
        } else {
            parse_stored_post_blocks
        };
        match parse(&case["blocks"]) {
            Ok(blocks) => json!({
                "blocks": blocks,
                "media": parse_stored_post_media_references(&case["media"], case["discoverable"] == true)
            }),
            Err(error) => json!({"code": error.code(), "message": error.to_string()}),
        }
    }).collect();
    println!("{}", Value::Array(output));
    ExitCode::SUCCESS
}
