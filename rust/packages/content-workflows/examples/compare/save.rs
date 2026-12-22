use super::*;
use ubeeq_content_workflows::commands::{
    Error,
    save::{Decision, Save, Step, WorkInput},
};

fn step(scope: Scope<'_>, test: &Value) -> Result<Value, Error> {
    let now = test["now"].as_str().unwrap();
    let op = &test["operation"];
    let id = op["draft"]["id"].as_str().unwrap();
    let state = State {
        receipt: Some(&test["receipt"]),
        ..Default::default()
    };
    let mut refs = References {
        can_manage_collections: true,
        ..Default::default()
    };
    let save = Save::parse(id, &test["body"])?;
    let accepted = save.plan(scope, state, &refs, &Value::Null, now)?;
    let Decision::Accepted(parent) = accepted.decision else {
        panic!()
    };
    let receipts = serde_json::from_value(test["children"].clone()).unwrap();
    let child = match parent.next(scope, op, &test["draft"], &receipts, true)? {
        Step::Assembled(ready) => return Ok(json!({"assembled":ready.work_ids()})),
        Step::Child(child) => child,
    };
    let plan = if let Some(unit) = child.reference() {
        let value = match unit {
            Unit::Work(id) => &test["works"][id],
            Unit::Collection(id) => &test["collections"][id],
        };
        refs.units.insert(
            unit.clone(),
            (!value.is_null()).then(|| Snapshot {
                profile: value.clone(),
                ordered_ids: None,
            }),
        );
        child.link(&refs, now)?
    } else {
        let id = child.work_id().unwrap();
        let input = WorkInput {
            work: test["works"].get(id),
            assets: test["assets"][id]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            prefixes: &["author/originals/"],
            occupied: &Default::default(),
            files: child
                .file_ids()?
                .into_iter()
                .map(|key| {
                    let row = &test["files"][&key];
                    (key, (!row.is_null()).then(|| row.clone()))
                })
                .collect(),
        };
        child.assemble(input, now, |work, _| {
            let mut projected = work.clone();
            projected["description"] = json!("Saved description");
            Ok(projected)
        })?
    };
    let mut out = json!({"draft":plan.draft,"child":plan.receipt_id,"record":plan.receipt});
    if let Some(work) = plan.work {
        out["work"] = work.work;
        out["assets"] = Value::Array(
            work.attachments
                .into_iter()
                .map(|entry| {
                    let mut row = json!({"attachment":entry.attachment,"asset":entry.asset});
                    if let Some(work) = entry.compatibility_work {
                        row["compatibility"] = work;
                    }
                    row
                })
                .collect(),
        );
    }
    Ok(out)
}
pub(super) fn compare(scope: Scope<'_>, test: &Value) -> Value {
    step(scope, test)
        .unwrap_or_else(|e| json!({"status":e.status,"code":e.code,"message":e.message}))
}
