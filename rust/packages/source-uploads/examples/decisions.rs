//! Offline contract probe. Only return test decisions and public audit fields.
use serde_json::{Value, json};
use std::io;
use ubeeq_source_uploads::{
    Error, Result, Scope, Session, cleanup_jobs, cleanup_records, repair_page,
};

fn evaluate(input: &Value) -> Result<Value> {
    let scope = Scope {
        instance: "fixture",
        cell: "c",
        region: "local",
        tenant: "tenant",
        creator: "creator",
        bucket: "bucket",
    };
    let now = input["now"].as_i64().ok_or(Error::InvalidRecord)?;
    let limit = input["limit"].as_u64().unwrap_or(1) as usize;
    match input["kind"].as_str() {
        Some("repair") => {
            let page = repair_page(
                scope,
                input["rows"].as_array().ok_or(Error::InvalidRecord)?,
                now,
                limit,
            )?;
            let selected = page
                .selected
                .iter()
                .map(|r| json!([r.file_id, r.removal]))
                .collect::<Vec<_>>();
            Ok(
                json!({"selected":selected,"after":page.selected.last().map(|r|&r.journal_id),"cursor":scope.cursor_id()?}),
            )
        }
        Some("cleanup") => {
            let files = input["files"].as_array().ok_or(Error::InvalidRecord)?;
            let at = input["through"].as_str().ok_or(Error::InvalidRecord)?;
            let mut result = Vec::new();
            for item in cleanup_jobs(scope, files, at, limit)? {
                let f = files
                    .iter()
                    .find(|r| r["fileId"] == item.file_id)
                    .ok_or(Error::InvalidRecord)?;
                let (file, mut audit) = cleanup_records(scope, f, now, input["fail"] == true)?;
                audit
                    .as_object_mut()
                    .ok_or(Error::InvalidRecord)?
                    .remove("auditId");
                result.push(json!({"file":file,"audit":audit}));
            }
            Ok(Value::Array(result))
        }
        Some("journal") => {
            let session = Session::read(scope, &input["row"])?;
            Ok(json!({"file":session.file_id(),"usage":session.accounting_key()}))
        }
        _ => Err(Error::InvalidRecord),
    }
}
fn main() -> io::Result<()> {
    let cases: Vec<Value> = serde_json::from_reader(io::stdin().lock())?;
    let output = cases
        .iter()
        .map(|input| evaluate(input).unwrap_or_else(|_| json!({"rejected":true})))
        .collect::<Vec<_>>();
    serde_json::to_writer(io::stdout().lock(), &output)?;
    Ok(())
}
