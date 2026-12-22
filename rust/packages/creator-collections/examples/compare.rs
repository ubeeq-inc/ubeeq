//! Synthetic, local parity driver. All timestamps and authority decisions
//! come from the caller. No repository, credentials or network are used.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_creator_collections::{Cover, Result, Scope, Slugs};

fn run(input: &Value) -> Result<Value> {
    let scope = Scope::authorize("t", "c", input["allowed"] == true)?;
    let before = &input["before"];
    let next = &input["next"];
    let existing = input["catalog"].as_array().unwrap();
    let slugs = if input["atomic"] == true {
        Slugs::ReservedOnCommit
    } else {
        Slugs::Snapshot(existing)
    };
    let cover = if input["canValidate"] == true {
        Cover::Checked(input.get("asset").filter(|v| v.is_object()))
    } else {
        Cover::Unsupported
    };
    let now = input["now"].as_str().unwrap();
    let mut writes = Vec::new();
    let response = match input["op"].as_str().unwrap() {
        "get" => scope.get("book", input.get("before"))?.clone(),
        "list" => {
            let mut rows = Vec::new();
            for row in existing
                .iter()
                .filter(|row| scope.visible(row, input["deleted"] == true))
            {
                let mut item = row.clone();
                item["workIds"] = input["priorIds"].clone();
                rows.push(item);
            }
            json!(rows)
        }
        "create" => {
            let mut item = scope.create(next, cover, slugs)?;
            writes.push(item.clone());
            item["workIds"] = json!([]);
            item
        }
        "update" => {
            let mut item = scope.update(before, next, cover, slugs)?;
            writes.push(item.clone());
            item["workIds"] = input["priorIds"].clone();
            item
        }
        "remove" => {
            writes.push(scope.remove(before, now)?);
            Value::Null
        }
        "replace" => {
            let requested =
                serde_json::from_value::<Vec<String>>(input["requested"].clone()).unwrap();
            let replacement =
                scope.replace(before, &requested, input["works"].as_array().unwrap(), now)?;
            writes.push(json!(replacement.members));
            replacement.view
        }
        _ => panic!("invalid test operation"),
    };
    Ok(json!({"response":response,"writes":writes}))
}

fn main() {
    let mut data = String::new();
    io::stdin().read_to_string(&mut data).unwrap();
    let inputs: Vec<Value> = serde_json::from_str(&data).unwrap();
    let output: Vec<_> = inputs
        .iter()
        .map(|input| {
            run(input)
                .unwrap_or_else(|e| json!({"code":e.code(),"message":e.message(),"writes":[]}))
        })
        .collect();
    println!("{}", serde_json::to_string(&output).unwrap());
}
