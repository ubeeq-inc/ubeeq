//! Local differential test bridge for the public metadata contracts.
use serde_json::{Value, json};
use ubeeq_deviantart_metadata::{description, gallery, public_ai_labels, review};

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
