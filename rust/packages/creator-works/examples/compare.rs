//! Compare only synthetic complete snapshots supplied on standard input.
use serde_json::{Value, json};
use std::io::{self, BufRead};
use ubeeq_creator_works::{Error, Proposal, Scope};

fn write(plan: Proposal) -> Value {
    json!({"expectedRevision":plan.expected_revision,"value":plan.work})
}

fn run(case: &Value) -> Result<Value, Error> {
    let scope = Scope {
        tenant: case["tenantId"].as_str().unwrap(),
        creator: case["creatorId"].as_str().unwrap(),
        allowed: case["allowed"] == true,
    };
    let snapshot = scope.inventory(case["works"].as_array().unwrap())?;
    let id = case["workId"].as_str().unwrap();
    match case["operation"].as_str().unwrap() {
        "availability" => Ok(json!(ubeeq_creator_works::content_availability(
            &case["input"],
            case["assets"].as_array().unwrap()
        ))),
        "get" => Ok(snapshot.get(id)?.clone()),
        "attach" => {
            let p = snapshot.attach(
                id,
                case["assets"].as_array().unwrap(),
                &case["input"],
                None,
                case["now"].as_str().unwrap(),
                |a| a["storage"]["verified"] == true,
            )?;
            assert!(p.superseded.is_none());
            Ok(
                json!({"previousRevision":p.previous_revision,"work":p.work,"asset":p.asset,"attachment":p.link}),
            )
        }
        "list" => Ok(json!(snapshot.list(
            case["query"].as_str().unwrap_or_default(),
            case["includeDeleted"] == true
        )?)),
        "create" => snapshot.create(&case["input"]).map(write),
        "revise" => snapshot
            .revise(id, &case["input"], case["now"].as_str().unwrap())
            .map(write),
        _ => panic!("unknown fixture"),
    }
}
fn main() {
    for row in io::stdin().lock().lines() {
        let case: Value = serde_json::from_str(&row.unwrap()).unwrap();
        let response =
            run(&case).unwrap_or_else(|e| json!({"error":e.code(),"message":e.message()}));
        println!("{response}");
    }
}
