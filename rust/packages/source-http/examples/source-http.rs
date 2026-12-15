//! Local contract fixture only. The host models guarded transactions and
//! versioned private objects. No process state is used by the HTTP library.
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    io,
    time::Duration,
};
use ubeeq_source_http as http;
use ubeeq_source_uploads::{
    Error, Originals, Removal, Result, Scope, Seal, Session, UploadStore,
    admission::{self, Actor, Change, Current, Decision},
    completion, finalization,
};
use ubeeq_storage::original_stream::ObjectStream;

const NOW: i64 = 1_800_000_000_000;
fn home() -> Scope<'static> {
    Scope {
        instance: "instance",
        tenant: "tenant",
        creator: "creator",
        cell: "cell",
        region: "ca-central-1",
        bucket: "cell",
    }
}
#[derive(Default)]
struct App {
    step: Value,
    auth: Cell<usize>,
    probes: Cell<usize>,
    revision: Cell<u64>,
    file: RefCell<Value>,
    journal: RefCell<Option<Value>>,
    intent: RefCell<Value>,
    events: RefCell<Vec<Value>>,
    bytes: RefCell<Vec<u8>>,
    receipt: RefCell<Option<Value>>,
    issues: Cell<usize>,
    writes: Cell<usize>,
    grants: Cell<usize>,
    settlements: Cell<usize>,
    finishes: Cell<usize>,
    revoked: Cell<bool>,
}
impl App {
    fn bump(&self) {
        self.revision.set(self.revision.get() + 1);
    }
    fn save(&self, value: &Value) {
        let mut row = self.journal.borrow_mut();
        let row = row.as_mut().unwrap();
        row["value"] = value.clone();
        row["revision"] = json!(row["revision"].as_u64().unwrap() + 1);
        self.bump();
    }
    fn actor(&self) -> &str {
        self.step["actor"].as_str().unwrap_or("owner")
    }
    fn flag(&self, key: &str) -> bool {
        self.step[key] == true
    }
    fn current(&self) -> Option<Value> {
        self.file
            .borrow()
            .is_object()
            .then(|| self.file.borrow().clone())
    }
}
impl admission::Host for &App {
    type Guard = u64;
    type Policy = u64;
    async fn observe(&self, actor: Actor<'_>) -> Result<Current<u64>> {
        if self.revoked.get() || actor.actor_id != self.actor() {
            return Err(Error::Scope);
        }
        assert_eq!(actor.scope, home());
        let creator = json!({"id":"creator","subjectId":"owner","homeCellId":"cell","instanceId":"instance","dataHomeRegion":"ca-central-1","dataHomeAssignedAt":"1970-01-01T00:00:00.000Z","routingRevision":1,"revision":1});
        Ok(Current {
            guard: self.revision.get(),
            file: self.file.borrow().clone(),
            journal: self.journal.borrow().clone(),
            access: json!({"actorUserId":actor.actor_id,"isAdmin":false,"expectedOwner":creator}),
            creator,
        })
    }
    async fn commit(&self, guard: u64, policy: Option<u64>, change: Change<'_>) -> Result<bool> {
        if self.revoked.get() || guard != self.revision.get() || policy.is_some_and(|g| g != guard)
        {
            return Ok(false);
        }
        match change {
            Change::Confirm => return Ok(!self.flag("stale")),
            Change::Create(row) => {
                assert!(self.journal.replace(Some(row.clone())).is_none());
                self.bump();
            }
            Change::Replace(v) => self.save(v),
            Change::Cancel { file, audit } => {
                self.file.replace(file.clone());
                self.events.borrow_mut().push(audit.clone());
                self.bump();
            }
        }
        Ok(true)
    }
    async fn reserve(&self, _: &Value) -> Result<Decision<()>> {
        Ok(if self.flag("denyQuota") {
            Decision::Deny(self.step["reason"].as_str().map(str::to_owned))
        } else {
            Decision::Allow(())
        })
    }
    async fn admission(&self, _: &Value) -> Result<Decision<u64>> {
        if self.flag("denyAdmission") {
            return Ok(Decision::Deny(Some("plan_limit".into())));
        }
        Ok(Decision::Allow(self.revision.get()))
    }
    async fn issue(&self, input: &Value) -> Result<Value> {
        self.issues.set(self.issues.get() + 1);
        let mut upload =
            json!({"uploadId":"opaque","object":input["object"],"expiresAt":input["expiresAt"]});
        if let Some(url) = self.step.get("url") {
            let mut parts = vec![
                json!({"partNumber":1,"expiresAt":input["expiresAt"],"url":url,"headers":{"x-test":"bound"}}),
            ];
            if self.flag("multipart") {
                parts.push(json!({"partNumber":2,"expiresAt":input["expiresAt"],"url":url}));
            }
            upload["parts"] = json!(parts);
        }
        if self.flag("revokeAtIssue") {
            self.revoked.set(true);
            self.bump();
        }
        Ok(upload)
    }
}
impl UploadStore for &App {
    async fn upload(&self, scope: Scope<'_>, id: &str) -> Result<Option<Value>> {
        assert_eq!(scope, home());
        let row = self.journal.borrow().clone();
        if let Some(r) = &row {
            assert_eq!(r["id"], id);
        }
        Ok(row)
    }
    async fn file(&self, scope: Scope<'_>, _: &str) -> Result<Option<Value>> {
        assert_eq!(scope, home());
        Ok(self.current())
    }
    async fn replace(&self, s: &Session<'_>, next: &Value, _: Option<&Value>) -> Result<()> {
        assert_eq!(s.record(), self.journal.borrow().as_ref().unwrap());
        self.save(next);
        Ok(())
    }
    async fn complete(&self, s: &Session<'_>, object: &Value) -> Result<()> {
        assert_eq!(s.record(), self.journal.borrow().as_ref().unwrap());
        let write = s.retain(object)?;
        if self.intent.borrow().is_null() {
            let mut pending = write.intent().pending().clone();
            pending["revision"] = json!(1);
            self.intent.replace(pending);
        }
        write.intent().acknowledged(&self.intent.borrow())?;
        if write.journal() != s.value() {
            self.save(write.journal());
        }
        Ok(())
    }
    async fn closed(&self, s: &Session<'_>, seal: &Value) -> Result<()> {
        self.save(s.close_with(seal)?.journal());
        Ok(())
    }
    async fn settle(&self, s: &Session<'_>, input: &Value) -> Result<()> {
        assert_eq!(s.durable_intent()?.input(), input);
        if self.flag("pending") {
            return Err(Error::AccountingPending);
        }
        if !self.intent.borrow().is_null() && self.intent.borrow()["value"]["state"] != "settled" {
            let mut i = self.intent.borrow().clone();
            i["value"] = s.durable_intent()?.acknowledged_value(&i)?;
            self.intent.replace(i);
            self.settlements.set(self.settlements.get() + 1);
            self.bump();
        }
        Ok(())
    }
    async fn settle_removal(&self, _: &Session<'_>, _: &Value) -> Result<()> {
        unreachable!()
    }
}
impl Originals for &App {
    async fn recover_completion(&self, _: &Session<'_>) -> Result<Option<Value>> {
        if self.flag("lostFinish") && self.finishes.get() == 0 {
            return Ok(None);
        }
        Ok(self.receipt.borrow().clone())
    }
    async fn seal(&self, _: &Session<'_>) -> Result<Seal> {
        if let Some(receipt) = self.receipt.borrow().clone() {
            return Ok(Seal::Completed(receipt));
        }
        Ok(Seal::Sealed(
            json!({"state":"sealed","proofId":"sealed","closedAt":"2027-01-15T08:00:00.000Z"}),
        ))
    }
    async fn remove_owned(&self, _: &Removal) -> Result<Value> {
        unreachable!()
    }
}
impl finalization::Host for &App {
    type Guard = u64;
    async fn observe(&self, s: &Session<'_>) -> Result<Option<finalization::Observation<u64>>> {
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
        if self.flag("failPrepare") {
            return Err(Error::Unavailable);
        }
        let obj = &s.value()["completedObject"];
        let mut metadata = file.get("metadata").cloned().unwrap_or_else(|| json!({}));
        metadata["verifiedOriginal"] = json!(true);
        Ok(
            json!({"sizeBytes":obj["byteLength"],"checksumSha256":obj["checksum"],"metadata":metadata}),
        )
    }
    async fn accept(
        &self,
        s: &Session<'_>,
        guard: u64,
        change: &finalization::Ready,
    ) -> Result<()> {
        assert_eq!(guard, self.revision.get());
        assert_eq!(s.record(), self.journal.borrow().as_ref().unwrap());
        assert_eq!(change.expected(), &*self.file.borrow());
        self.file.replace(change.file().clone());
        self.events.borrow_mut().push(change.audit().clone());
        self.save(change.journal());
        Ok(())
    }
}
impl completion::Host for &App {
    async fn finish_provider(&self, _: &Session<'_>) -> Result<Value> {
        self.finishes.set(self.finishes.get() + 1);
        if self.flag("lostFinish") {
            return Err(Error::Uncertain);
        }
        self.receipt.borrow().clone().ok_or(Error::Unavailable)
    }
    async fn record(&self, s: &Session<'_>, receipt: &Value) -> Result<completion::Attempt> {
        UploadStore::complete(self, s, receipt).await?;
        let row = self.journal.borrow().as_ref().unwrap().clone();
        let actual = Session::read(s.scope(), &row)?;
        finalization::finalize(self, &actual, || NOW).await?;
        Ok(completion::Attempt::Recorded)
    }
    async fn policy(&self, _: &Session<'_>, _: bool) -> Result<Decision<u64>> {
        if self.flag("denyCompletion") {
            return Ok(Decision::Deny(Some("plan_limit".into())));
        }
        Ok(Decision::Allow(self.revision.get()))
    }
    async fn evidence(
        &self,
        actor: Actor<'_>,
        intent_id: &str,
        audit_id: &str,
    ) -> Result<completion::Evidence<u64>> {
        let current = admission::Host::observe(self, actor).await?;
        let intent = self.intent.borrow().clone();
        assert_eq!(intent["id"], intent_id);
        let audit = self
            .events
            .borrow()
            .iter()
            .find(|a| a["auditId"] == audit_id)
            .cloned();
        Ok(completion::Evidence {
            current,
            intent,
            audit,
        })
    }
    async fn read_version(&self, _: &Session<'_>) -> Result<Option<Value>> {
        Ok(self.receipt.borrow().clone())
    }
    async fn wait(&self, _: Duration) {}
}

struct Read {
    object: Value,
    bytes: Option<Vec<u8>>,
}
impl ObjectStream for Read {
    type Chunk = Vec<u8>;
    fn object(&self) -> &Value {
        &self.object
    }
    async fn next(&mut self) -> ubeeq_storage::Result<Option<Vec<u8>>> {
        Ok(self.bytes.take())
    }
    fn close(&mut self) {
        self.bytes = None;
    }
}
struct Chunks {
    segments: std::vec::IntoIter<Vec<u8>>,
    reads: usize,
}
impl http::Incoming for Chunks {
    async fn next(&mut self) -> http::Result<Option<Vec<u8>>> {
        self.reads += 1;
        Ok(self.segments.next())
    }
}
impl http::Files for &App {
    type Stream = Read;
    fn scope(&self) -> Scope<'_> {
        let mut scope = home();
        if self.flag("foreign") {
            scope.tenant = "other"
        }
        if self.flag("wrongCell") {
            scope.cell = "other"
        }
        scope
    }
    fn maximum_bytes(&self) -> u64 {
        16 * 1024 * 1024
    }
    fn local(&self) -> bool {
        self.flag("localDirectory")
    }
    async fn verify_storage(&self) -> http::Result<()> {
        if self.flag("offline") {
            return Err(http::Error::Unavailable);
        }
        Ok(())
    }
    async fn access(
        &self,
        actor: &str,
        op: http::Operation,
        id: Option<&str>,
        work: Option<&str>,
    ) -> http::Result<http::View<u64>> {
        let count = self.probes.get() + 1;
        self.probes.set(count);
        if count <= self.step["conflicts"].as_u64().unwrap_or_default() as usize {
            return Err(http::Error::ReadConflict);
        }
        if op != http::Operation::Cancel && self.flag("hold") {
            return Err(http::Error::public(
                423,
                "safety_hold",
                "A current Creator hold blocks this original operation.",
            ));
        }
        let mut files = vec![];
        if (id.is_some() || op == http::Operation::List)
            && let Some(mut f) = self.current()
        {
            if self.flag("otherCreator") {
                f["creatorId"] = json!("other")
            }
            if self.flag("otherTenant") {
                f["tenantId"] = json!("other")
            }
            if self.flag("dupFile") {
                files.push(f.clone());
            }
            files.push(f);
        }
        let work = work
            .filter(|_| self.flag("knownWork"))
            .map(|k| json!({"id":k,"creatorId":"creator","tenantId":"tenant"}));
        Ok(http::View {
            guard: self.revision.get(),
            actor: if self.flag("wrongActor") {
                "other"
            } else {
                actor
            }
            .into(),
            permission: if self.flag("viewer") {
                http::Permission::Read
            } else {
                http::Permission::Edit
            },
            files,
            journal: self.journal.borrow().clone(),
            work,
        })
    }
    fn model(&self, file: &Value) -> http::Result<Value> {
        let mut file = file.clone();
        file["opaque"] = json!({"retained":true});
        if self.flag("rewrite") {
            file["sizeBytes"] = json!(0)
        }
        Ok(file)
    }
    async fn stage(&self, guard: u64, file: &Value, audit: &Value) -> http::Result<()> {
        assert_eq!(guard, self.revision.get());
        assert!(self.current().is_none());
        if self.flag("race") {
            return Err(http::Error::ReadConflict);
        }
        assert_eq!(audit["detail"]["fileId"], file["fileId"]);
        assert_eq!(audit["actorUserId"], self.actor());
        self.events.borrow_mut().push(audit.clone());
        self.file.replace(file.clone());
        self.bump();
        Ok(())
    }
    async fn accept<B: http::Incoming>(
        &self,
        s: &Session<'_>,
        body: &mut http::CheckedBody<'_, B>,
    ) -> http::Result<()> {
        if self.flag("undrained") {
            return Ok(());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = body.next().await? {
            bytes.extend(chunk);
        }
        assert_eq!(s.record(), self.journal.borrow().as_ref().unwrap());
        let mut object = s.value()["object"].clone();
        object["versionId"] = json!("version-1");
        object["writtenAt"] = json!("2027-01-15T08:00:00.000Z");
        assert!(self.receipt.replace(Some(object)).is_none());
        self.bytes.replace(bytes);
        self.writes.set(self.writes.get() + 1);
        Ok(())
    }
    async fn download(&self, receipt: &Value, deadline: i64) -> http::Result<http::Delivery<Read>> {
        assert_eq!(deadline, NOW + 60_000);
        assert_eq!(receipt, self.receipt.borrow().as_ref().unwrap());
        self.grants.set(self.grants.get() + 1);
        if let Some(link) = self.step["link"].as_str() {
            return Ok(http::Delivery::Link {
                url: link.into(),
                expires_at: self.step["expires"]
                    .as_str()
                    .unwrap_or("2027-01-15T08:01:00.000Z")
                    .into(),
            });
        }
        let mut object = receipt.clone();
        if self.flag("wrongVersion") {
            object["versionId"] = json!("other");
        }
        let mut bytes = self.bytes.borrow().clone();
        if self.flag("corrupt") {
            bytes[0] ^= 1;
        }
        Ok(http::Delivery::Stream(Read {
            object,
            bytes: Some(bytes),
        }))
    }
}
impl http::Host for App {
    type Stream = Read;
    type Context<'a> = &'a App;
    // The reference server rejects customer sessions before handler dispatch.
    async fn authenticate(&self) -> http::Result<Value> {
        self.auth.set(self.auth.get() + 1);
        if self.flag("authDenial") {
            return Err(http::Error::public(
                403,
                "original_access_unavailable",
                "Original access is unavailable.",
            ));
        }
        if self.flag("anonymous") {
            return Err(http::Error::public(
                401,
                "authentication_required",
                "A verified session is required.",
            ));
        }
        Ok(
            json!({"subject":{"id":self.actor(),"roles":["creator"],"accountScope":if self.flag("buyer"){"customer_account"}else{"creator_account"}},"expiresAt":if self.flag("expired"){"2000-01-01T00:00:00Z"}else{"2030-01-01T00:00:00Z"}}),
        )
    }
    fn home(&self) -> http::Home<'_> {
        let h = home();
        http::Home {
            tenant: h.tenant,
            instance: h.instance,
            cell: h.cell,
            region: h.region,
        }
    }
    fn now_ms(&self) -> i64 {
        NOW + self.step["elapsed"].as_i64().unwrap_or_default()
    }
    async fn resolve(&self, _: &str, target: http::Target<'_>) -> http::Result<&App> {
        match target {
            http::Target::Creator(c) if c != "creator" => Err(http::Error::public(
                404,
                "creator_not_found",
                "Creator not found.",
            )),
            http::Target::File(id) if self.file.borrow()["fileId"] != id => Err(
                http::Error::public(404, "file_not_found", "Original not found."),
            ),
            _ => Ok(self),
        }
    }
    async fn directory(&self, _: &str) -> http::Result<Vec<&App>> {
        Ok(if self.flag("duplicate") {
            vec![self, self]
        } else {
            vec![self]
        })
    }
}

impl App {
    async fn run(&mut self, step: Value) -> Value {
        self.step = step;
        self.probes.set(0);
        self.auth.set(0);
        let input = &self.step;
        let path = input["path"].as_str().unwrap().replace(
            "{id}",
            self.file.borrow()["fileId"].as_str().unwrap_or("missing"),
        );
        let request = http::Request {
            method: input["method"].as_str().unwrap_or("GET"),
            path: &path,
            creator_query: input["query"].as_str(),
            content_type: input["contentType"].as_str(),
            content_length: input["contentLength"].as_str(),
        };
        let segments: Vec<Vec<u8>> = input
            .get("segments")
            .map(|s| serde_json::from_value(s.clone()).unwrap())
            .unwrap_or_default();
        let mut body = Chunks {
            reads: 0,
            segments: segments.into_iter(),
        };
        let mut limits = http::Limits::default();
        if let Some(max) = input["maxJson"].as_u64() {
            limits.maximum_json = max as usize
        }
        if let Some(max) = input["maxProxy"].as_u64() {
            limits.maximum_proxy = max
        }
        let response = http::handle(self, &request, &mut body, limits).await;
        assert_eq!(response.is_some(), http::handles(&request));
        let mut out = json!({"reads":body.reads,"auth":self.auth.get(),"probes":self.probes.get(),"issues":self.issues.get(),"writes":self.writes.get(),"finishes":self.finishes.get(),"grants":self.grants.get(),"settlements":self.settlements.get(),"audit":self.events.borrow().len()});
        if let Some(r) = response {
            out["status"] = json!(r.status);
            out["headers"] = json!(r.headers);
            match r.body {
                http::Body::Json(value) => out["body"] = value,
                http::Body::Empty => {}
                http::Body::Stream(mut stream) => {
                    let mut data = vec![];
                    loop {
                        match stream.next().await {
                            Ok(Some(chunk)) => data.extend(chunk),
                            Ok(None) => break,
                            Err(_) => {
                                out["streamError"] = json!(true);
                                break;
                            }
                        }
                    }
                    out["bytes"] = json!(data);
                }
            }
        }
        out
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let cases: Vec<Vec<Value>> = serde_json::from_reader(io::stdin())?;
    let mut out = Vec::new();
    for case in cases {
        let mut app = App::default();
        let mut rows = Vec::new();
        for step in case {
            rows.push(app.run(step).await);
        }
        out.push(rows);
    }
    serde_json::to_writer(io::stdout(), &out)?;
    Ok(())
}
