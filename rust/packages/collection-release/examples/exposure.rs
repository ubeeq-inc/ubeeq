//! Local differential driver for baseline proposals. Synthetic inputs only.
use serde_json::{Value, json};
use ubeeq_collection_release::{exposure, instant, plans::PlanError};

fn propose(input: &Value) -> Result<Value, PlanError> {
    let baseline = &input["baseline"];
    let release = input["releaseId"].as_str().unwrap();
    let revision = input["expectedRevision"].as_u64().unwrap();
    match input["operation"].as_str().unwrap() {
        "finish" => exposure::finish(baseline, revision, release),
        "record" => exposure::record(
            baseline,
            revision,
            release,
            input["requirements"].as_array().unwrap(),
            input["observations"].as_array().unwrap(),
            instant(input["now"].as_str().unwrap()).unwrap(),
        ),
        _ => panic!("unrecognized fixture"),
    }
}

fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let actual: Vec<Value> = cases
        .iter()
        .map(|input| match propose(input) {
            Ok(row) => json!({"output":row}),
            Err(e) => json!({"error":e.code}),
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &actual).unwrap();
}
