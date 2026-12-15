//! Local differential-test driver. Reads one JSON array from stdin.
use serde_json::{Value, json};
use ubeeq_announcement_templates::{blocks, presentation, render, render_text, template_links};
fn main() {
    let requests: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let responses: Vec<Value> = requests
        .iter()
        .map(|request| {
            let result = match request["text"].as_str() {
                Some(s) => render_text(s, &request["values"]).map(Value::String),
                None if request["linksOnly"] == true => {
                    template_links(&request["template"]).map(Value::Array)
                }
                None if request["blocksOnly"] == true => blocks(
                    &request["template"],
                    request["platform"].as_str(),
                    request["destinationKey"].as_str(),
                )
                .map(Value::Array),
                None if request["presentationOnly"] == true => presentation(
                    &request["template"],
                    request["platform"].as_str(),
                    request["destinationKey"].as_str(),
                ),
                None => render(request).map(Value::Array),
            };
            match result {
                Ok(output) => json!({"output":output}),
                Err(error) => json!({"error":error.code()}),
            }
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &responses).unwrap();
}
