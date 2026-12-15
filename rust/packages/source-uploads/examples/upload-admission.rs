//! Deterministic local authority and physical adapter for the contract fixture.
//! All journal rows, including simulated capabilities, come from test input.
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::io;
use ubeeq_source_uploads::{
    Error, Originals, Removal, Result, Scope, Seal, Session, UploadStore,
    admission::{self, Actor, Change, Current, Decision, Failure, Host},
};

#[path = "upload-admission/completion_fixture.rs"]
mod completion_fixture;

struct Fixture<'a> {
    input: &'a Value,
    file: RefCell<Value>,
    row: RefCell<Option<Value>>,
    intent: RefCell<Value>,
    reads: Cell<u64>,
    at: Cell<usize>,
    guard: Cell<u64>,
    revoked: Cell<bool>,
    conflicts: Cell<usize>,
    events: RefCell<Vec<Value>>,
    calls: RefCell<Vec<Value>>,
}
impl Fixture<'_> {
    fn step(&self) -> &Value {
        &self.input["steps"][self.at.get()]
    }
    fn record(&self, k: &str, v: &Value) {
        self.calls.borrow_mut().push(json!([k, v]));
    }
    fn replace_value(&self, value: &Value) {
        let mut row = self.row.borrow_mut();
        let row = row.as_mut().unwrap();
        row["value"] = value.clone();
        row["revision"] = json!(row["revision"].as_u64().unwrap() + 1);
    }
    async fn run(&self, scope: Scope<'_>) -> Value {
        let step = self.step();
        let actor = Actor {
            scope,
            actor_id: step["actor"].as_str().unwrap(),
            file_id: self.input["file"]["fileId"].as_str().unwrap(),
        };
        let clock = || step["now"].as_i64().unwrap();
        let response = if step["action"] == "complete" {
            ubeeq_source_uploads::completion::complete(self, actor, step["currentPolicy"] == true)
                .await
                .map(admission::Outcome::into_value)
        } else if step["action"] == "cancel" {
            admission::cancel(self, actor, step["revision"].as_u64().unwrap(), clock)
                .await
                .map(admission::Outcome::into_value)
        } else {
            admission::initiate(
                self,
                actor,
                step["checksum"].as_str().unwrap(),
                step["duration"].as_i64().unwrap(),
                clock,
            )
            .await
            .map(admission::Issued::into_value)
        };
        let reply = match response {
            Ok(v) => v,
            Err(Failure::Refused { status, code }) => json!({"code":code,"status":status}),
            Err(Failure::Store(e)) => json!({"error":format!("{e:?}")}),
        };
        json!({"reply":reply,"journal":self.row.borrow().as_ref().map(|r|&r["value"]),
            "file":*self.file.borrow(),"events":*self.events.borrow(),"calls":self.calls.take()})
    }
}

impl Host for Fixture<'_> {
    type Guard = u64;
    type Policy = u64;
    async fn observe(&self, actor: Actor<'_>) -> Result<Current<u64>> {
        if self.revoked.get() {
            return Err(Error::Scope);
        }
        let access = self.step().get("access").cloned().unwrap_or_else(|| {
            json!({
            "actorUserId":actor.actor_id,"isAdmin":false,"expectedOwner":self.input["creator"]})
        });
        Ok(Current {
            guard: self.guard.get(),
            file: self.file.borrow().clone(),
            journal: self.row.borrow().clone(),
            creator: self.input["creator"].clone(),
            access,
        })
    }
    async fn commit(&self, guard: u64, policy: Option<u64>, change: Change<'_>) -> Result<bool> {
        let step = self.step();
        if guard != self.guard.get() || policy.is_some_and(|n| n != guard) {
            return Ok(false);
        }
        if matches!(change, Change::Confirm) && step["revokeAtConfirm"] == true {
            self.revoked.set(true);
            return Ok(false);
        }
        if self.conflicts.get() > 0 {
            self.conflicts.set(self.conflicts.get() - 1);
            return Ok(false);
        }
        match change {
            Change::Confirm => (),
            Change::Create(row) => {
                assert!(self.row.borrow().is_none());
                self.row.replace(Some(row.clone()));
            }
            Change::Replace(value) => {
                assert_eq!(policy.is_some(), value["phase"] == "issued");
                self.replace_value(value);
                if policy.is_some() && step["lostIssue"] == true {
                    return Err(Error::Uncertain);
                }
            }
            Change::Cancel { file, audit } => {
                self.events.borrow_mut().push(audit.clone());
                self.file.replace(file.clone());
            }
        }
        self.guard.set(guard + 1);
        Ok(true)
    }
    async fn reserve(&self, input: &Value) -> Result<Decision<()>> {
        self.record("reserve", input);
        Ok(if self.step()["deny"] == "reserve" {
            Decision::Deny(None)
        } else {
            Decision::Allow(())
        })
    }
    async fn admission(&self, input: &Value) -> Result<Decision<u64>> {
        if self.step()["deny"] == "admission" {
            Ok(Decision::Deny(Some("policy_denied".into())))
        } else {
            assert_eq!(input["operation"], "upload.original");
            Ok(Decision::Allow(self.guard.get()))
        }
    }
    async fn issue(&self, input: &Value) -> Result<Value> {
        self.record("issue", input);
        if self.step()["revokeAtIssue"] == true {
            self.guard.set(self.guard.get() + 1);
            self.revoked.set(true);
        }
        let expires = &input["expiresAt"];
        Ok(
            json!({"uploadId":"opaque","object":input["object"],"expiresAt":expires,
                 "parts":[{"partNumber":1,"expiresAt":if self.step()["badPart"]==true{Value::Null}else{expires.clone()}}]}),
        )
    }
}

impl UploadStore for Fixture<'_> {
    async fn upload(&self, _: Scope<'_>, id: &str) -> Result<Option<Value>> {
        let value = self.row.borrow();
        if let Some(row) = value.as_ref() {
            assert_eq!(row["id"], id);
        }
        Ok(value.clone())
    }
    async fn file(&self, _: Scope<'_>, _: &str) -> Result<Option<Value>> {
        Ok(Some(self.file.borrow().clone()))
    }
    async fn replace(&self, s: &Session<'_>, next: &Value, _: Option<&Value>) -> Result<()> {
        assert_eq!(self.row.borrow().as_ref(), Some(s.record()));
        self.replace_value(next);
        Ok(())
    }
    async fn complete(&self, s: &Session<'_>, object: &Value) -> Result<()> {
        let write = s.retain(object)?;
        if self.intent.borrow().is_null() {
            let mut pending = write.intent().pending().clone();
            pending["revision"] = json!(1);
            self.intent.replace(pending);
        }
        write.intent().acknowledged(&self.intent.borrow())?;
        if write.journal() != s.value() {
            self.replace_value(write.journal());
        }
        Ok(())
    }
    async fn closed(&self, s: &Session<'_>, seal: &Value) -> Result<()> {
        let write = s.close_with(seal)?;
        self.replace_value(write.journal());
        Ok(())
    }
    async fn settle(&self, s: &Session<'_>, input: &Value) -> Result<()> {
        assert_eq!(s.durable_intent()?.input(), input);
        if self.step()["pending"] == true {
            return Err(Error::AccountingPending);
        }
        if !self.intent.borrow().is_null() {
            let mut i = self.intent.borrow().clone();
            i["value"] = s.durable_intent()?.acknowledged_value(&i)?;
            self.intent.replace(i);
        }
        Ok(())
    }
    async fn settle_removal(&self, _: &Session<'_>, _: &Value) -> Result<()> {
        unreachable!()
    }
}
impl Originals for Fixture<'_> {
    async fn recover_completion(&self, s: &Session<'_>) -> Result<Option<Value>> {
        self.record("recover", &completion_fixture::request(s));
        let step = self.step();
        let after_submit = self.calls.borrow().iter().any(|r| r[0] == "complete");
        Ok(
            (step["existing"] == true || (after_submit && step["absent"] != true))
                .then(|| step["physical"].clone()),
        )
    }
    async fn seal(&self, s: &Session<'_>) -> Result<Seal> {
        self.record("seal",&json!({"uploadId":s.value()["provider"]["uploadId"],"cellId":s.scope().cell,"creatorId":s.scope().creator}));
        if self.step()["revokeAtSeal"] == true {
            self.revoked.set(true);
        }
        if let Some(object) = self.step().get("winner") {
            return Ok(Seal::Completed(object.clone()));
        }
        Ok(Seal::Sealed(self.step()["seal"].clone()))
    }
    async fn remove_owned(&self, _: &Removal) -> Result<Value> {
        unreachable!()
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let input: Vec<Value> = serde_json::from_reader(io::stdin())?;
    let mut output = vec![];
    for case in &input {
        let scope = &case["scope"];
        let scope = Scope {
            instance: scope["instanceId"].as_str().unwrap(),
            tenant: scope["tenantId"].as_str().unwrap(),
            creator: scope["creatorId"].as_str().unwrap(),
            cell: scope["cellId"].as_str().unwrap(),
            region: scope["region"].as_str().unwrap(),
            bucket: case["bucket"].as_str().unwrap(),
        };
        let fixture = Fixture {
            input: case,
            reads: Cell::default(),
            intent: RefCell::new(case["intent"].clone()),
            at: Cell::default(),
            file: RefCell::new(case["file"].clone()),
            row: RefCell::new(case.get("row").cloned()),
            guard: Cell::default(),
            revoked: Cell::default(),
            conflicts: Cell::default(),
            events: RefCell::default(),
            calls: RefCell::default(),
        };
        let mut steps = vec![];
        for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            fixture.at.set(i);
            fixture.reads.set(0);
            fixture.revoked.set(false);
            fixture
                .conflicts
                .set(step["conflicts"].as_u64().unwrap_or_default() as usize);
            steps.push(fixture.run(scope).await);
        }
        output.push(steps);
    }
    serde_json::to_writer(io::stdout(), &output)?;
    Ok(())
}
