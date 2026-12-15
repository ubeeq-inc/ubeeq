//! In-memory transaction and provider doubles for the completion comparison.
//! Use the real source finalizer, including its metadata and receipt checks.
use super::*;
use std::time::Duration;
use ubeeq_source_uploads::{completion, finalization};

pub(super) fn request(s: &Session<'_>) -> Value {
    let v = s.value();
    json!({"uploadId":v["provider"]["uploadId"],"cellId":s.scope().cell,"creatorId":s.scope().creator,"checksum":v["object"]["checksum"],"byteLength":v["object"]["byteLength"]})
}

impl finalization::Host for Fixture<'_> {
    type Guard = u64;
    async fn observe(&self, s: &Session<'_>) -> Result<Option<finalization::Observation<u64>>> {
        if self.step()["deny"] == "admission" {
            return Ok(None);
        }
        let actor = Actor {
            scope: s.scope(),
            actor_id: s.value()["actorId"].as_str().unwrap(),
            file_id: s.file_id(),
        };
        let current = admission::Host::observe(self, actor).await?;
        let grant = if self.intent.borrow()["value"]["state"] == "settled" {
            finalization::Grant::SettledUnderCurrentPolicy(self.intent.borrow().clone())
        } else {
            finalization::Grant::Reserved
        };
        Ok(Some(finalization::Observation {
            guard: current.guard,
            creator: current.creator,
            access: current.access,
            file: current.file,
            grant,
        }))
    }
    async fn prepare(&self, s: &Session<'_>, file: &Value) -> Result<Value> {
        self.record(
            "prepare",
            &json!([file,s.value()["completedObject"],{"actorId":s.value()["actorId"]}]),
        );
        Ok(self.step()["prepared"].clone())
    }
    async fn accept(
        &self,
        s: &Session<'_>,
        guard: u64,
        change: &finalization::Ready,
    ) -> Result<()> {
        assert_eq!(guard, self.guard.get());
        assert_eq!(s.record(), self.row.borrow().as_ref().unwrap());
        assert_eq!(change.expected(), &*self.file.borrow());
        self.file.replace(change.file().clone());
        self.events.borrow_mut().push(change.audit().clone());
        self.replace_value(change.journal());
        Ok(())
    }
}

impl completion::Host for Fixture<'_> {
    async fn finish_provider(&self, session: &Session<'_>) -> Result<Value> {
        self.record("complete", &request(session));
        if self.step()["lost"] == true {
            return Err(Error::Uncertain);
        }
        Ok(self.step()["physical"].clone())
    }
    async fn record(&self, s: &Session<'_>, receipt: &Value) -> Result<completion::Attempt> {
        UploadStore::complete(self, s, receipt).await?;
        if self.step()["retired"] == true {
            return Ok(completion::Attempt::Retired);
        }
        let row = self.row.borrow().as_ref().unwrap().clone();
        let actual = Session::read(s.scope(), &row)?;
        finalization::finalize(self, &actual, || self.step()["now"].as_i64().unwrap()).await?;
        if self.step()["lostCommit"] == true {
            return Err(Error::Uncertain);
        }
        Ok(completion::Attempt::Recorded)
    }
    async fn policy(&self, s: &Session<'_>, reserved: bool) -> Result<Decision<u64>> {
        assert_eq!(s.file_id(), self.file.borrow()["fileId"]);
        if self.step()["denyPolicy"] == true || self.step()["denyPending"] == true && reserved {
            return Ok(Decision::Deny(Some("policy_denied".into())));
        }
        Ok(Decision::Allow(self.guard.get()))
    }
    async fn evidence(
        &self,
        actor: Actor<'_>,
        intent_id: &str,
        audit_id: &str,
    ) -> Result<completion::Evidence<u64>> {
        let step = self.step();
        self.reads.set(self.reads.get() + 1);
        if step["revokeAfterCommit"] == true {
            self.revoked.set(true);
        }
        let mut current = admission::Host::observe(self, actor).await?;
        let mut intent = self.intent.borrow().clone();
        assert_eq!(intent["id"], intent_id);
        let mut audit = self
            .events
            .borrow()
            .iter()
            .find(|a| a["auditId"] == audit_id)
            .cloned();
        match step["damage"].as_str() {
            Some("audit") => audit.as_mut().unwrap()["detail"]["objectVersion"] = json!("another"),
            Some("auditRevision") => audit.as_mut().unwrap()["detail"]["revision"] = json!(50),
            Some("actor") => audit.as_mut().unwrap()["actorUserId"] = json!("other"),
            Some("missing") => audit = None,
            Some("intent") => intent["value"]["input"]["storageBytesDelta"] = json!(1),
            Some("home") => intent["homeCellId"] = json!("other"),
            Some("file") => current.file["checksumSha256"] = json!("b".repeat(64)),
            Some("provider") => {
                current.journal.as_mut().unwrap()["value"]["provider"]["uploadId"] = json!("other")
            }
            _ => (),
        }
        if self.reads.get() <= step["readRaces"].as_u64().unwrap_or(0) {
            self.guard.set(self.guard.get() + 1);
        }
        Ok(completion::Evidence {
            current,
            intent,
            audit,
        })
    }
    async fn read_version(&self, session: &Session<'_>) -> Result<Option<Value>> {
        self.record(
            "readVersion",
            &session.value()["completedObject"]["versionId"],
        );
        if self.step()["missingPhysical"] == true {
            return Ok(None);
        }
        Ok(Some(self.step()["physical"].clone()))
    }
    async fn wait(&self, duration: Duration) {
        assert!(duration <= Duration::from_millis(25));
        let step = self.step();
        if self.reads.get() == 2 && step["successor"].is_object() {
            // A second writer, with its own capability, won. Install the
            // checkpoint without ever calling this attempt's finalizer.
            let successor = &step["successor"];
            self.file.replace(successor["file"].clone());
            self.events.borrow_mut().push(successor["audit"].clone());
            let mut row = self.row.borrow().as_ref().unwrap()["value"].clone();
            row["phase"] = json!("completed");
            self.replace_value(&row);
        }
    }
}
