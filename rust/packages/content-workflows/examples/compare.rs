//! Local comparison for trusted synthetic fixtures.
use serde_json::Value;
use std::io::{self, BufRead};
use ubeeq_content_workflows::Scope;
fn main() {
    let s = Scope::new("tenant", "author").unwrap();
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let rows = input["rows"].as_array().unwrap();
        let id = input["id"].as_str();
        let value = match input["command"].as_str().unwrap() {
            "workflows" => s.workflows(rows),
            "presets" => s.presets(rows, id),
            "detail" => s.workflow(id.unwrap(), &rows[0]),
            "export" => s.export(rows, input["presets"].as_array().unwrap()),
            _ => panic!("unknown fixture"),
        };
        println!("{}", value.unwrap())
    }
}
