//! Local comparison for trusted synthetic fixtures.
use serde_json::Value;
use serde_json::json;
use std::io::{self, BufRead};
use ubeeq_content_workflows::Scope;
use ubeeq_content_workflows::commands::{
    Action, Command, Dependency, References, Snapshot, State, Unit, WorkMedia,
};

fn edit(s: Scope<'_>, input: &Value) -> Value {
    let id = input["id"].as_str().unwrap();
    let body = &input["body"];
    let now = input["now"].as_str().unwrap();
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
    let result = if input["action"] == "refresh" {
        Command::refresh(id, body).and_then(|cmd| {
            let mut references = References {
                can_manage_collections: input["manager"] == true,
                ..Default::default()
            };
            if let Some(row) = state.draft.filter(|_| state.receipt.is_none()) {
                for (unit, need) in cmd.dependencies(s, row, references.can_manage_collections)? {
                    let data = match &unit {
                        Unit::Work(k) => &input["targets"]["work"][k],
                        Unit::Collection(k) => &input["targets"]["collection"][k],
                    };
                    let value = (!data.is_null()).then(|| Snapshot {
                        profile: data["profile"].clone(),
                        ordered_ids: (need == Dependency::RevisionAndOrder)
                            .then(|| serde_json::from_value(data["order"].clone()).unwrap()),
                    });
                    references.units.insert(unit, value);
                }
            }
            cmd.plan_refresh(s, state, now, &references)
        })
    } else {
        let action = match input["action"].as_str().unwrap() {
            "cancel" => Action::Cancel,
            "reviewed" => Action::ApplyReviewedPreset,
            "apply" => Action::ApplyPreset,
            _ => panic!("unknown action"),
        };
        Command::parse(action, id, body).and_then(|cmd| cmd.plan(s, state, now))
    };
    match result {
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
