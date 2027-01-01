//! Local differential test bridge for the public metadata contracts.
use serde_json::{Value, json};
use ubeeq_deviantart_metadata::{description, gallery, order, public_ai_labels, review};

fn advance(case: &Value) -> Result<Value, order::Error> {
    let ids: Vec<String> = serde_json::from_value(case["requested"].clone()).unwrap();
    let mut state = if let Some(saved) = case.get("checkpoint") {
        order::Checkpoint::resume(saved, &ids)?
    } else {
        order::Checkpoint::start(ids.clone())?
    };
    for step in case["steps"].as_array().unwrap() {
        let next = state.next_action()?;
        assert_eq!(json!(next), step["action"]);
        state = match next {
            order::Next::Read { .. } => {
                let items: Vec<String> = serde_json::from_value(step["items"].clone()).unwrap();
                state.page(&items, step["next"].as_str().map(String::from))?
            }
            order::Next::Move { .. } => {
                let attempt = state.begin_move()?;
                if step["uncertain"] == true {
                    order::Checkpoint::resume(&json!(attempt), &ids)?
                } else {
                    attempt.accepted()?
                }
            }
            order::Next::Verified { .. } => panic!("unexpected continuation"),
        };
    }
    Ok(json!(state.next_action()?))
}

fn main() -> Result<(), serde_json::Error> {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock())?;
    let mut results = Vec::new();
    for case in cases {
        let value = match case["operation"].as_str().expect("test operation") {
            "review" => match review::fields(&case["remote"], &case["update"]) {
                Ok(checks) => json!(checks),
                Err(_) => json!({"invalid":true}),
            },
            "text" => {
                let s = case["value"].as_str().unwrap();
                match description::plain_text(s) {
                    Ok(text) => json!({"text":text,"title":description::title(s)}),
                    Err(_) => json!({"invalid":true}),
                }
            }
            "order" => {
                let scope = order::Scope {
                    tenant: case["tenant"].as_str().unwrap(),
                    creator: case["creator"].as_str().unwrap(),
                    account: case["account"].as_str().unwrap(),
                };
                let inventory = order::Inventory {
                    works: case["works"].as_array().unwrap(),
                    publications: case["publications"].as_array().unwrap(),
                    galleries: case["galleries"].as_array().unwrap(),
                    jobs: case["jobs"].as_array().unwrap(),
                };
                match order::plan(scope, &case["request"], inventory) {
                    Ok(plans) => json!(plans),
                    Err(error) => json!({"message":error.message}),
                }
            }
            "advance" => advance(&case).unwrap_or_else(|e| json!(e)),
            "capabilities" => json!(gallery::CAPABILITIES),
            "read" => json!(public_ai_labels(
                case["html"].as_str().unwrap(),
                case["url"].as_str().unwrap()
            )),
            "create" => match gallery::create_form(&case["value"]) {
                Ok(form) => json!({"form":form}),
                Err(error) => json!(error),
            },
            "publish" => {
                let ids: Vec<String> = serde_json::from_value(case["ids"].clone())?;
                match gallery::publication_form(&ids, case["feature"].as_bool().unwrap()) {
                    Ok(form) => json!({"form":form}),
                    Err(error) => json!(error),
                }
            }
            _ => panic!("unexpected test operation"),
        };
        results.push(value);
    }
    serde_json::to_writer(std::io::stdout().lock(), &results)
}
