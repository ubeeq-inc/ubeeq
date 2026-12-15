//! Synthetic in-process inputs. Never echo provider capabilities or errors.
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::io;
use ubeeq_source_uploads::{Error, Result, Scope, Session, finalization::*};
struct Local(Value, Cell<usize>, RefCell<Option<Value>>);
impl Host for Local {
    type Guard = usize;
    async fn observe(&self, _: &Session<'_>) -> Result<Option<Observation<Self::Guard>>> {
        let i = self.1.get();
        self.1.set(i + 1);
        let o = &self.0["reads"][i];
        if o["denied"] == true {
            return Ok(None);
        }
        let grant = if o["settled"] == true {
            Grant::SettledUnderCurrentPolicy(self.0["intent"].clone())
        } else {
            Grant::Reserved
        };
        Ok(Some(Observation {
            guard: i,
            creator: self.0["creator"].clone(),
            file: o["file"].clone(),
            access: o["access"].clone(),
            grant,
        }))
    }
    async fn prepare(&self, _: &Session<'_>, _: &Value) -> Result<Value> {
        if self.1.get() != 1 {
            return Err(Error::Conflict);
        }
        Ok(self.0["prepared"].clone())
    }
    async fn accept(&self, s: &Session<'_>, guard: usize, change: &Ready) -> Result<()> {
        if self.1.get() != 2
            || guard != 1
            || self.2.borrow().is_some()
            || change.expected() != &self.0["reads"][guard]["file"]
            || change.journal()["completedObject"] != s.value()["completedObject"]
            || change.journal()["usageIntentId"] != s.value()["usageIntentId"]
        {
            return Err(Error::Conflict);
        }
        self.2.replace(Some(
            json!({"file":change.file(),"audit":change.audit(),"phase":change.journal()["phase"]}),
        ));
        Ok(())
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let input: Vec<Value> = serde_json::from_reader(io::stdin())?;
    let mut out = vec![];
    for item in input {
        let scope = Scope {
            instance: "fixture",
            cell: "c",
            region: "local",
            tenant: "tenant",
            creator: "creator",
            bucket: "bucket",
        };
        let host = Local(item, Cell::new(0), RefCell::new(None));
        let s = Session::read(scope, &host.0["row"]).expect("valid fixture");
        let result = finalize(&host, &s, || 120_000).await;
        assert_eq!(result == Ok(Outcome::Activated), host.2.borrow().is_some());
        out.push(host.2.take());
    }
    serde_json::to_writer(io::stdout(), &out)?;
    Ok(())
}
