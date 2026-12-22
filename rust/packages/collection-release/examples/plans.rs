//! Compare JSON fixtures locally. No storage or network clients.
use serde_json::{Value, json};
use ubeeq_collection_release::observations::Destination;
use ubeeq_collection_release::plans::{self, PlanError};

fn run(input: &Value) -> Result<Value, PlanError> {
    let plan = &input["plan"];
    let revision = input["expectedRevision"].as_u64().unwrap_or(0);
    let now = input["now"].as_str().unwrap_or_default();
    match input["operation"].as_str().unwrap() {
        "destination" => Destination::from_binding(&input["binding"])
            .map(|v| json!({"binding":v.binding(),"key":v.key()}))
            .map_err(|_| PlanError {
                code: "INVALID_INPUT",
                message: "A bounded, nonempty identity is required.",
            }),
        "defaults" => plans::preferences::defaults(input["timeZone"].as_str().unwrap()),
        "schedule" => plans::preferences::validate_schedule(&input["timing"], &input["latePolicy"])
            .map(|_| Value::Null),
        "preferences" => plans::preferences::validate(&input["settings"]).map(|_| Value::Null),
        "create" => plans::create(&input["fields"]),
        "evaluate" => plans::evaluate(input),
        "reserve" => plans::reserve(plan, revision, now, input["announcementId"].as_str()),
        "complete" => plans::complete(
            plan,
            revision,
            input["announcementId"].as_str().unwrap(),
            now,
        ),
        "send" => plans::check_send(input).map(|_| Value::Null),
        "replace" => plans::replace_unsent(input),
        "row" => plans::logical_row(plan),
        "aggregate" => {
            let expected: Vec<_> = input["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap())
                .collect();
            Ok(json!(plans::aggregate(
                &expected,
                input["steps"].as_array().unwrap()
            )))
        }
        _ => panic!("Unrecognized fixture"),
    }
}
fn main() {
    let inputs: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let output: Vec<_> = inputs
        .iter()
        .map(|input| {
            if input["operation"] == "resolve" {
                match plans::preferences::resolve(&input["layers"]) {
                    Ok(result) => json!({"result":result}),
                    Err(e) => json!({"error":e.code,"message":e.message}),
                }
            } else {
                match run(input) {
                    Ok(result) => json!({"result":result}),
                    Err(e) => json!({"error":e.code,"message":e.message}),
                }
            }
        })
        .collect();
    serde_json::to_writer(std::io::stdout().lock(), &output).unwrap();
}
