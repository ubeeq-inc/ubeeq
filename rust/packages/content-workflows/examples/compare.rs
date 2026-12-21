//! Local comparison for trusted synthetic fixtures.
use serde_json::Value;
use serde_json::json;
use std::io::{self, BufRead};
use ubeeq_content_workflows::Scope;
use ubeeq_content_workflows::commands::{Action, Command, State, WorkMedia};

fn edit(s: Scope<'_>, input: &Value) -> Value {
    let action = match input["action"].as_str().unwrap() {
        "cancel" => Action::Cancel,
        "reviewed" => Action::ApplyReviewedPreset,
        "apply" => Action::ApplyPreset,
        _ => panic!("unknown action"),
    };
    let work_media = input["works"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, row)| {
            let value = (!row.is_null()).then(|| WorkMedia {
                kind: row["kind"].as_str().unwrap().into(),
                gallery_components: row["components"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect(),
            });
            (k.clone(), value)
        })
        .collect();
    let state = State {
        draft: input.get("row"),
        receipt: input.get("receipt"),
        presets: input["presets"].as_array().unwrap(),
        work_media,
    };
    match Command::parse(action, input["id"].as_str().unwrap(), &input["body"])
        .and_then(|c| c.plan(s, state, input["now"].as_str().unwrap()))
    {
        Ok(plan) => {
            let mut result = json!({"status":200,"body":plan.response});
            if let Some(update) = plan.update {
                result["draft"] = update.draft;
                result["receipt"] = update.receipt;
            }
            result
        }
        Err(e) => json!({"status":e.status,"body":{"code":e.code,"message":e.message}}),
    }
}

fn main() {
    let s = Scope::new("tenant", "author").unwrap();
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if input["command"] == "edit" {
            println!("{}", edit(s, &input));
            continue;
        }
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
