//! Local comparison for trusted synthetic fixtures.
use serde_json::Value;
use serde_json::json;
use std::io::{self, BufRead};
use ubeeq_content_workflows::Scope;
use ubeeq_content_workflows::commands::{
    Action, Command, Dependency, References, Snapshot, State, Unit, WorkMedia,
};

use ubeeq_content_workflows::commands::presets::{Capture, Operation, PresetCommand, WorkSetup};

fn preset_edit(s: Scope<'_>, input: &Value, state: State<'_>) -> Value {
    let capture = input["action"] == "capture";
    let kind = if capture {
        Operation::Capture
    } else {
        Operation::Revise
    };
    let command = PresetCommand::parse(kind, input["id"].as_str().unwrap(), &input["body"]);
    let seed = capture.then(|| Capture {
        preset_id: input["presetId"].as_str().unwrap(),
        setup: input["workId"].as_str().map(|work_id| WorkSetup {
            tenant_id: "tenant",
            creator_id: "author",
            work_id,
            settings: input.get("setup"),
        }),
    });
    match command.and_then(|cmd| cmd.plan(s, state, input["now"].as_str().unwrap(), seed)) {
        Ok(plan) => {
            let mut result = json!({"status":200,"body":plan.response});
            if let Some(update) = plan.update {
                result["versions"] = Value::Array(update.versions);
                result["receipt"] = update.receipt;
            }
            result
        }
        Err(e) => json!({"status":e.status,"body":{"code":e.code,"message":e.message}}),
    }
}

fn accept_save(s: Scope<'_>, input: &Value, state: State<'_>) -> Value {
    use ubeeq_content_workflows::commands::save::{Decision, Save};
    let result = Save::parse(input["id"].as_str().unwrap(), &input["body"]).and_then(|save| {
        let mut refs = References {
            can_manage_collections: input["manager"] == true,
            ..Default::default()
        };
        if let Some(row) = state.draft.filter(|_| state.receipt.is_none()) {
            for unit in save.dependencies(s, row, refs.can_manage_collections)? {
                let value = match &unit {
                    Unit::Work(id) => &input["targets"]["work"][id],
                    Unit::Collection(id) => &input["targets"]["collection"][id],
                };
                refs.units.insert(
                    unit,
                    (!value.is_null()).then(|| Snapshot {
                        profile: value["profile"].clone(),
                        ordered_ids: None,
                    }),
                );
            }
        }
        save.plan(
            s,
            state,
            &refs,
            &input["defaults"],
            input["now"].as_str().unwrap(),
        )
    });
    match result {
        Ok(plan) => {
            let mut out = match plan.decision {
                Decision::Accepted(op) => {
                    json!({"status":200,"body":{"state":"accepted","draft":op.snapshot(),"id":op.operation_id()}})
                }
                Decision::Incomplete(row) => json!({"status":200,"body":row}),
            };
            if let Some(update) = plan.update {
                out["draft"] = update.draft;
                out["receipt"] = update.receipt;
                if let Some(operation) = update.operation {
                    out["operation"] = operation;
                }
            }
            out
        }
        Err(e) => json!({"status":e.status,"body":{"code":e.code,"message":e.message}}),
    }
}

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
    if input["action"] == "accept-save" {
        return accept_save(s, input, state);
    }
    if input["command"] == "preset-edit" {
        return preset_edit(s, input, state);
    }
    let result = if input["action"] == "patch" {
        use ubeeq_content_workflows::commands::revise::Revise;
        Revise::parse(id, body)
            .and_then(|cmd| cmd.plan(s, state.draft, state.receipt, input["manager"] == true, now))
    } else if input["action"] == "refresh" {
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

fn begin(s: Scope<'_>, input: &Value) -> Value {
    use ubeeq_content_workflows::commands::begin::{Begin, Collection, Start, Subject, Work};
    let result = Begin::parse(input["actor"].as_str().unwrap(), &input["body"]).and_then(|cmd| {
        let receipt = input.get("receipt");
        let manager = input["manager"].as_bool().unwrap();
        if receipt.is_some() {
            return cmd.plan(s, manager, receipt, None);
        }
        let order: Vec<String> = input["order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let profile = &input["profile"];
        let subject = cmd.target(manager)?.map(|unit| {
            if profile.is_null() {
                return Subject::Missing;
            }
            match unit {
                Unit::Work(_) => Subject::Work(Work {
                    profile,
                    assets: input["assets"].as_array().unwrap(),
                    discovery_opted_in: input["discovery"] == true,
                }),
                Unit::Collection(_) => Subject::Collection(Collection {
                    profile,
                    ordered_ids: &order,
                    members: input["members"].as_array().unwrap(),
                    catalogue: input["catalogue"].as_array().unwrap(),
                    initial: input["initial"].as_str(),
                }),
            }
        });
        cmd.plan(
            s,
            manager,
            None,
            Some(Start {
                draft_id: input["draftId"].as_str().unwrap(),
                now: input["now"].as_str().unwrap(),
                default_settings: &input["settings"],
                previous: input["previous"].as_array().unwrap(),
                creator_initial: input["creatorInitial"].as_str(),
                subject,
            }),
        )
    });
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

fn object(s: Scope<'_>, input: &Value) -> Value {
    use ubeeq_content_workflows::commands::objects::{
        Evidence, InspectedOriginal, ObjectCommand, Required,
    };
    let id = input["id"].as_str().unwrap();
    let body = &input["body"];
    let cmd = match input.get("objectId").and_then(Value::as_str) {
        Some(object_id) => ObjectCommand::complete(id, object_id, body),
        None => ObjectCommand::append(id, body),
    };
    let result = cmd.and_then(|cmd| {
        let row = input.get("row");
        let receipt = input.get("receipt");
        let mut evidence = Evidence {
            can_manage: input["manager"] == true,
            ..Default::default()
        };
        match cmd.dependencies(s, row, evidence.can_manage, receipt)? {
            Required::None => {}
            Required::Profile(unit) => {
                let (kind, id) = match unit {
                    Unit::Collection(id) => ("collection", id),
                    Unit::Work(id) => ("work", id),
                };
                evidence.profile = input["targets"][kind][id].get("profile");
            }
            Required::Assets(ids) => {
                for id in ids {
                    let value = input["assets"].get(&id).unwrap();
                    evidence
                        .assets
                        .insert(id, (!value.is_null()).then_some(value));
                }
            }
            Required::Original(id) => {
                let file = input.get("file");
                cmd.check_original(s, &id, file)?;
                evidence.original = Some(InspectedOriginal {
                    inspected: file.unwrap(),
                    current: input.get("current").or(file),
                    sha256: input["checksum"].as_str().unwrap(),
                });
            }
        };
        cmd.plan(s, row, receipt, evidence, input["now"].as_str().unwrap())
    });
    match result {
        Ok(plan) => {
            let mut out = json!({"status":200,"body":plan.response});
            if let Some(write) = plan.update {
                out["draft"] = write.draft;
                out["receipt"] = write.receipt;
            }
            out
        }
        Err(e) => json!({"status":e.status,"body":{"code":e.code,"message":e.message}}),
    }
}

fn stage(s: Scope<'_>, input: &Value) -> Value {
    use ubeeq_content_workflows::commands::objects::stage::{Intake, Stage, StageError};
    let body = &input["body"];
    let result = Stage::parse(input["id"].as_str().unwrap(), body)
        .map_err(StageError::from)
        .and_then(|cmd| {
            let local = input["local"] == true;
            let prefix = if local {
                "author/originals/"
            } else {
                "private-originals/author/originals/"
            };
            let work = body["upload"]["publishingWorkId"]
                .as_str()
                .and_then(|k| input["targets"]["work"][k].get("profile"));
            cmd.plan(
                s,
                Intake {
                    draft: input.get("row"),
                    receipt: input.get("receipt"),
                    current_file: input.get("current"),
                    prefix,
                    max_bytes: if local { 1024 } else { 5 * 1024u64.pow(3) },
                    publishing_work: work,
                    now: input["now"].as_str().unwrap(),
                },
            )
        });
    match result {
        Ok(plan) => {
            let mut out = json!({"status":200,"body":plan.response});
            if let Some(write) = plan.update {
                out["draft"] = write.draft;
                out["receipt"] = write.receipt;
                out["file"] = plan.response["file"].clone();
            }
            out
        }
        Err(e) => json!({"status":e.status,"body":{"code":e.code,"message":e.message}}),
    }
}

#[path = "compare/save.rs"]
mod save;

fn main() {
    let s = Scope::new("tenant", "author").unwrap();
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if input["command"] == "save-child" {
            println!("{}", save::compare(s, &input));
            continue;
        }
        if input["command"] == "stage" {
            println!("{}", stage(s, &input));
            continue;
        }
        if input["command"] == "object" {
            println!("{}", object(s, &input));
            continue;
        }
        if input["command"] == "begin" {
            println!("{}", begin(s, &input));
            continue;
        }
        if input["command"] == "edit" || input["command"] == "preset-edit" {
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
