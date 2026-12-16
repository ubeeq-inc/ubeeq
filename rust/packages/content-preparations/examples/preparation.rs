//! Local differential driver. The records and synthetic permissions here are
//! fixtures only. Hosts must bind transactions to actual regional authority.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_content_preparations::{Error, Record, Result, Scope, View, next};

struct Fixture<'a>(&'a Value);
impl View for Fixture<'_> {
    fn scope(&self) -> Scope<'_> {
        Scope {
            tenant: "tenant",
            creator: "creator",
            cell: "cell",
        }
    }
    fn authorize(&self, actor: &str, manage: bool) -> Result<()> {
        if self.0["home"] != "cell"
            || actor != "owner"
            || self.0["active"] != true
            || self.0["editor"] != true
            || manage && self.0["manager"] != true
        {
            return Err(Error::AccessDenied);
        }
        Ok(())
    }
    fn read(&self, kind: Record, id: &str) -> Result<Option<Value>> {
        let map = match kind {
            Record::Draft => "draft",
            Record::Operation => "operation",
            Record::Receipt => "receipt",
            Record::Work => "work",
            Record::Collection => "collection",
            Record::SourceFile => "sourceFile",
        };
        if self.0["failRead"] == map {
            return Err(Error::Unavailable);
        }
        Ok(self.0[map].get(id).cloned())
    }
    fn validate(&self, _: &Value) -> Result<()> {
        if self.0["invalid"] == true {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    fn require_available_slug(&self, work_id: &str, slug: &str) -> Result<()> {
        if self.0["work"]
            .as_object()
            .unwrap()
            .values()
            .any(|v| v["workId"] != work_id && v["slug"] == slug)
        {
            return Err(Error::RevisionConflict);
        }
        Ok(())
    }
    fn assets(&self, work_id: &str) -> Result<Vec<Value>> {
        Ok(self.0["assets"][work_id]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    fn organization(&self) -> Result<Value> {
        Ok(self.0["organization"].clone())
    }
    fn metadata(&self, work: &Value, settings: &Value) -> Result<Value> {
        let mut next = work.clone();
        next["tags"] = settings["shared"]["tags"].clone();
        if self.0["otherOwner"] == true {
            next["creatorId"] = json!("other")
        }
        Ok(next)
    }
}

fn main() {
    let mut s = String::new();
    io::stdin().read_to_string(&mut s).unwrap();
    let inputs: Vec<Value> = serde_json::from_str(&s).unwrap();
    let replies = inputs
        .iter()
        .map(|v| {
            let outcome = next(
                &Fixture(v),
                v["id"].as_str().unwrap(),
                "save",
                "2026-11-14T00:00:00.000Z",
            );
            match outcome {
                Ok(step) => json!(step),
                Err(error) => json!({"error":error}),
            }
        })
        .collect::<Vec<_>>();
    println!("{}", Value::Array(replies));
}
