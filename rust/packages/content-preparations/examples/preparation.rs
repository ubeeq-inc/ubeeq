//! Local differential driver. The records and synthetic permissions here are
//! fixtures only. Hosts must bind transactions to actual regional authority.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_content_preparations::{Error, Record, Result, Scope, View, commands, next};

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

impl commands::Editor for Fixture<'_> {
    fn actor(&self) -> &str {
        self.0["actor"].as_str().unwrap_or("owner")
    }
    fn context(&self, _: &Value) -> Result<commands::Context> {
        let c = &self.0["context"];
        Ok(commands::Context {
            prior: self.0["draft"]
                .as_object()
                .unwrap()
                .values()
                .cloned()
                .collect(),
            creator_preference: c["creatorPreference"].clone(),
            unit_preference: c["unitPreference"].clone(),
            discovery: c["discovery"].clone(),
            resolved: serde_json::from_value(c["resolved"].clone()).unwrap_or_default(),
            direct: serde_json::from_value(c["direct"].clone()).unwrap_or_default(),
            collections: serde_json::from_value(c["collections"].clone()).unwrap_or_default(),
        })
    }
    fn components(&self, work_id: &str) -> Result<Vec<Value>> {
        self.assets(work_id)
    }
    fn asset(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.0["asset"].get(id).cloned())
    }
    fn inspection(&self, id: &str) -> Result<Option<commands::Inspection>> {
        Ok(self.0["inspected"].get(id).map(|f| commands::Inspection {
            file: f.clone(),
            checksum: self.0["observations"]
                .get(id)
                .unwrap_or(&f["checksumSha256"])
                .as_str()
                .unwrap_or_default()
                .to_string(),
        }))
    }
    fn prepare_upload(&self, id: &str, _: &Value, _: &str) -> Result<Value> {
        assert_eq!(self.0["prepared"]["fileId"], id);
        Ok(self.0["prepared"].clone())
    }
    fn default_settings(&self) -> Result<Value> {
        Ok(self.0["defaults"].clone())
    }
    fn presets(&self) -> Result<Vec<Value>> {
        if self.0["failRead"] == "preset" {
            return Err(Error::Unavailable);
        }
        Ok(self.0["presets"].as_array().cloned().unwrap_or_default())
    }
}

impl commands::Catalogue for Fixture<'_> {
    fn works(&self) -> Result<Vec<Value>> {
        Ok(self.0["work"]
            .as_object()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }
    fn collections(&self) -> Result<Vec<Value>> {
        Ok(self.0["context"]["collections"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    fn member_ids(&self, id: &str) -> Result<Vec<String>> {
        if let Some(members) = self.0["members"].get(id) {
            return Ok(serde_json::from_value(members.clone()).unwrap());
        }
        Ok(serde_json::from_value(self.0["context"]["direct"].clone()).unwrap_or_default())
    }
}

impl commands::Setups for Fixture<'_> {
    fn history(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self.0["versions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["id"] == id)
            .cloned()
            .collect())
    }
    fn capture_setup(&self, _: &Value) -> Result<Value> {
        Ok(self.0["setup"].clone())
    }
    fn validate_setup(&self, _: &Value) -> Result<()> {
        if self.0["invalid"] == true {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}

impl commands::http::Studio for Fixture<'_> {
    fn enabled(&self) -> bool {
        self.0["enabled"] != false
    }
    fn durable_drafts(&self) -> bool {
        true
    }
    fn uploads_enabled(&self) -> bool {
        self.0["uploads"] == true
    }
    fn capabilities(&self) -> Result<commands::http::Capabilities> {
        Ok(commands::http::Capabilities {
            offerings: vec![],
            destinations: vec![json!({"id":"local"})],
            announcement_destinations: vec![],
            management_url: "/studio/local".into(),
        })
    }
    fn preset_versions(&self) -> Result<Vec<Value>> {
        self.0["versions"]
            .as_array()
            .cloned()
            .ok_or(Error::Unavailable)
    }
    fn release(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.0["release"].get(id).cloned())
    }
    fn release_actor_allowed(&self, actor: &str, manager: bool) -> Result<bool> {
        Ok(self.0["originalActor"] == actor && (!manager || self.0["originalManager"] == true))
    }
    fn drafts(&self) -> Result<Vec<Value>> {
        if let Some(order) = self.0["draftOrder"].as_array() {
            return Ok(order
                .iter()
                .filter_map(|id| self.0["draft"].get(id.as_str()?).cloned())
                .collect());
        }
        Ok(self.0["draft"]
            .as_object()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }
    fn accepted(&self, id: &str) -> Result<Option<Value>> {
        Ok(self.0["operation"]
            .as_object()
            .and_then(|records| {
                records
                    .values()
                    .find(|row| row["draft"]["id"] == id && row["state"] == "accepted")
            })
            .cloned())
    }
}

impl commands::representations::Media for Fixture<'_> {
    fn native_binding(
        &self,
        work: &Value,
    ) -> std::result::Result<Option<Value>, commands::Failure> {
        Ok(self.0["bindings"]
            .get(work["workId"].as_str().unwrap())
            .cloned())
    }
    fn representation(&self, id: &str) -> std::result::Result<Option<Value>, commands::Failure> {
        Ok(self.0["representations"].get(id).cloned())
    }
    fn full_file(&self, _: &Value, asset: &Value) -> std::result::Result<Value, commands::Failure> {
        self.0["fullFiles"]
            .get(asset["assetId"].as_str().unwrap())
            .cloned()
            .ok_or(Error::Unavailable.into())
    }
    fn uploaded(&self, source: &Value) -> std::result::Result<Value, commands::Failure> {
        self.0["uploadsById"]
            .get(source["fileId"].as_str().unwrap())
            .cloned()
            .ok_or(Error::Unavailable.into())
    }
    fn generated(
        &self,
        _: &Value,
        asset: &Value,
        recipe: &Value,
    ) -> std::result::Result<Value, commands::Failure> {
        let result = &self.0["renders"][asset["assetId"].as_str().unwrap()];
        if result["recipe"] != *recipe {
            return Err(Error::RevisionConflict.into());
        }
        Ok(result["file"].clone())
    }
}

fn review_media(
    v: &Value,
    read: commands::review_media::Read,
) -> std::result::Result<Value, commands::Failure> {
    use commands::review_media::{File, Source, connected_missing, unavailable};
    if v["deny"] == true {
        return Err(unavailable());
    }
    let key = match read.source() {
        Source::Representation { work, component } if work["workId"] == "one" => {
            &component["file"]["objectKey"]
        }
        Source::Representation { .. } => return Err(unavailable()),
        Source::Staged { file } => &file["privateKey"],
        Source::Connected {
            command,
            component_id,
        } => command["reviewed"]
            .get(component_id)
            .ok_or_else(connected_missing)?,
        Source::AnnouncementFile { media_key, .. } | Source::AnnouncementImage { media_key } => {
            &v["aliases"][media_key]
        }
    };
    let raw = &v["files"][key.as_str().ok_or_else(unavailable)?];
    let bytes = raw["bytes"]
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .map(|b| {
            b.as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(unavailable)
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let reply = read.finish(
        File {
            bytes,
            mime_type: raw["mime"].as_str().ok_or_else(unavailable)?.to_owned(),
            filename: raw["filename"].as_str().map(str::to_owned),
        },
        v["after"].as_str().unwrap_or("2026-11-14T00:00:01.000Z"),
        v["maximum"].as_u64().unwrap_or(4096) as usize,
    )?;
    Ok(json!({"status":200,"headers":reply.headers,"body":reply.body}))
}

// Each callback records what Rust sent the host. The oracle records the
// corresponding inputs independently while running the real coordinator.
struct Documents<'a> {
    fixture: &'a Value,
    trace: std::cell::RefCell<Vec<Value>>,
}
type AuthoringResult<T> = std::result::Result<T, commands::Failure>;
impl commands::announcement::Documents for Documents<'_> {
    fn render(&self, spec: &Value) -> AuthoringResult<Vec<Value>> {
        if let Some(rendered) = self.fixture["renderResults"].as_array() {
            let mut trace = self.trace.borrow_mut();
            let index = trace.iter().filter(|v| v[0] == "render").count();
            trace.push(json!(["render", spec]));
            return rendered
                .get(index)
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| Error::Unavailable.into());
        }
        self.trace.borrow_mut().push(json!(["render", spec]));
        let key = spec["destinationKey"].as_str().unwrap_or("base");
        self.fixture["rendered"][key]
            .as_array()
            .cloned()
            .ok_or_else(|| Error::Unavailable.into())
    }
    fn parse(&self, document: &Value, works: &[String]) -> AuthoringResult<Value> {
        self.trace
            .borrow_mut()
            .push(json!(["parse", document, works]));
        let mut content = document.clone();
        content["text"] = json!("Saved announcement text");
        if document["url"].is_string() {
            content["primary"] = json!({"url":document["url"]});
        }
        Ok(content)
    }
    fn for_destination(&self, document: &Value, id: &str) -> AuthoringResult<Value> {
        self.trace
            .borrow_mut()
            .push(json!(["destination", document, id]));
        Ok(document.clone())
    }
    fn validate(&self, content: &Value, options: &[&Value], rules: &Value) -> AuthoringResult<()> {
        self.trace
            .borrow_mut()
            .push(json!(["validate", content, options, rules]));
        if self.fixture["reject"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(())
    }
    fn validate_trigger(&self, trigger: &Value) -> AuthoringResult<()> {
        self.trace.borrow_mut().push(json!(["trigger", trigger]));
        if self.fixture["invalidTrigger"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(())
    }
}

fn announce(
    v: &Value,
    request: commands::announcement::Request,
) -> AuthoringResult<(Value, Value, Value)> {
    use commands::announcement::{Change, Context, Staged};
    let f = &v["host"];
    let host = Documents {
        fixture: f,
        trace: Default::default(),
    };
    let ctx = Context {
        creator: &f["creator"],
        primary: f.get("link"),
        origin: f["origin"].as_str(),
        destinations: f["destinations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
        rules_revision: &f["rulesRevision"],
        activation: f["activation"] == true,
        draft_provider: f["provider"].as_str().unwrap_or_default(),
    };
    let staged = Staged {
        blocks: f["blocks"].as_array().cloned().unwrap_or_default(),
        files: f["files"].as_array().cloned().unwrap_or_default(),
    };
    let view = Fixture(v.get("finalView").unwrap_or(v));
    let (body, writes) =
        match request.finish(&view, ctx, &host, staged, f.get("existing").cloned())? {
            Change::Create { publication } => {
                (publication.clone(), json!([{"publication":publication}]))
            }
            Change::Existing { publication } => (publication, json!([])),
            Change::Review {
                draft,
                release,
                response,
            } => (response, json!([{"draft":draft},{"release":release}])),
        };
    Ok((body, writes, Value::Array(host.trace.into_inner())))
}

impl commands::release::review::Evidence for Fixture<'_> {
    fn is_native(&self, destination: &str) -> bool {
        destination == "native"
    }
    fn connected_runtime(&self) -> bool {
        self.0["connectedRuntime"] == true
    }
    fn publications(&self, id: &str) -> AuthoringResult<Vec<Value>> {
        Ok(self.0["publications"][id]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    fn collection_offer(&self, id: &str) -> AuthoringResult<Option<Value>> {
        if self.0["offersOffline"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(self.0["offers"].get(id).cloned())
    }
    fn validate_release_time(&self, civil: &Value) -> AuthoringResult<()> {
        if civil
            == &json!({"instant":"2099-06-06T18:00:00.000Z","localDateTime":"2099-06-06T18:00:00","offsetMinutes":0,"timeZone":"Etc/UTC"})
        {
            Ok(())
        } else {
            Err(Error::InvalidInput.into())
        }
    }
    fn publish_allowed(&self, work: &Value) -> AuthoringResult<bool> {
        Ok(self.0["held"] != work["workId"])
    }
    fn members(&self, id: &str) -> AuthoringResult<Vec<Value>> {
        Ok(self.0["children"][id]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    fn verify_live_preview(&self, _work: &Value, _publication: &Value) -> AuthoringResult<()> {
        if self.0["stalePreview"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(())
    }
    fn validate_trigger(&self, trigger: &Value) -> AuthoringResult<()> {
        if self.0["invalidTrigger"] == true
            || (trigger["behaviour"] != "off" && self.0["targeted"] != true)
        {
            return Err(Error::Unavailable.into());
        }
        Ok(())
    }
}

fn native_review(
    v: &Value,
    view: &Fixture<'_>,
    request: &commands::http::Request,
) -> AuthoringResult<commands::release::review::Prepared> {
    let ctx = commands::release::review::Context {
        creator: &v["creator"],
        rules_revision: &v["rulesRevision"],
        activation: v["activation"] == true,
        destinations: v["destinations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    };
    use commands::release::review::Review;
    let facts = commands::announcement::Context {
        primary: v.get("primary"),
        origin: v["origin"].as_str(),
        creator: ctx.creator,
        rules_revision: ctx.rules_revision,
        destinations: ctx.destinations,
        activation: ctx.activation,
        draft_provider: "local",
    };
    let id = v["nonce"].as_str().unwrap_or("fresh");
    let at = v["at"].as_str().unwrap();
    let prepared = if v["targeted"] == true && v["unsupportedHost"] != true {
        use commands::release::review::{ReviewWithTargets, prepare_with_targets};
        let docs = Documents {
            fixture: v,
            trace: std::cell::RefCell::default(),
        };
        let create = || commands::release::review::Context {
            creator: facts.creator,
            rules_revision: facts.rules_revision,
            activation: facts.activation,
            destinations: facts.destinations,
        };
        match prepare_with_targets(view, request, id, at, ctx, view, &docs)? {
            ReviewWithTargets::Untargeted(review) => review,
            ReviewWithTargets::Targeted(continuation) => {
                let mut current = create();
                if v["catalogueChanged"] == true {
                    current.destinations = &[];
                }
                let result = continuation.finish(
                    view,
                    current,
                    v["origin"].as_str().unwrap_or(""),
                    &docs,
                    |id| {
                        v["baselines"]
                            .get(id)
                            .cloned()
                            .ok_or_else(|| Error::Unavailable.into())
                    },
                    |step| {
                        let capture = &v["stages"][step.name()];
                        assert_eq!(step.media(), &capture["selection"]);
                        Ok(commands::announcement::Staged {
                            blocks: capture["blocks"].as_array().unwrap().clone(),
                            files: capture["files"].as_array().unwrap().clone(),
                        })
                    },
                )?;
                assert_eq!(
                    docs.trace.into_inner(),
                    v["expectedTrace"].as_array().unwrap().clone()
                );
                return result.ok_or_else(|| Error::RevisionConflict.into());
            }
        }
    } else {
        commands::release::review::prepare(view, request, id, at, ctx, view)?
    };
    match prepared {
        Review::Ready(record) => Ok(*record),
        Review::Draft(continuation) => {
            assert_eq!(
                continuation.request().review().unwrap()["action"],
                v["actionName"]
            );
            let docs = Documents {
                fixture: v,
                trace: std::cell::RefCell::default(),
            };
            let staged = commands::announcement::Staged {
                blocks: v["blocks"].as_array().cloned().unwrap_or_default(),
                files: v["files"].as_array().cloned().unwrap_or_default(),
            };
            let result = continuation.finish(view, facts, &docs, staged)?;
            assert_eq!(
                docs.trace.into_inner(),
                v["expectedTrace"].as_array().unwrap().clone()
            );
            Ok(result)
        }
    }
}

impl commands::release::review::accept::Authority for Fixture<'_> {
    fn release_receipt(&self, id: &str) -> AuthoringResult<Option<Value>> {
        if self.0["receiptOffline"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(self.0["releaseReceipts"].get(id).cloned())
    }

    fn guard_media(&self, review: &str, files: &[Value]) -> AuthoringResult<()> {
        if self.0["guardedReview"] != review || self.0["guardedFiles"] != json!(files) {
            return Err(Error::Unavailable.into());
        }
        Ok(())
    }
}

impl commands::release::review::accept::work::Execution for Fixture<'_> {
    fn output_allowed(
        &self,
        work: &Value,
        output: &Value,
        full: Option<&Value>,
    ) -> AuthoringResult<bool> {
        if self.0["offlinePolicy"] == true {
            return Err(Error::Unavailable.into());
        }
        assert_eq!(output["subject"]["id"], work["workId"]);
        if let Some(v) = full {
            assert_eq!(output["subject"], v["subject"]);
        }
        Ok(self.0["policyDenied"] != work["workId"])
    }
}

impl commands::release::review::accept::collection::Execution for Fixture<'_> {
    fn collection_destination(&self) -> AuthoringResult<&str> {
        Ok(self.0["galleryDestination"].as_str().unwrap_or("native"))
    }

    fn collection_checkpoint(&self, id: &str) -> AuthoringResult<Option<String>> {
        assert_eq!(self.0["workStep"], id);
        Ok(self.0["checkpoint"].as_str().map(str::to_owned))
    }

    fn member_allowed(&self, work: &Value, publication: &Value) -> AuthoringResult<bool> {
        assert_eq!(work["workId"], publication["workId"]);
        if self.0["memberOffline"] == true {
            return Err(Error::Unavailable.into());
        }
        Ok(self.0["excludedMember"] != work["workId"])
    }
}

fn work_step(v: &Value, view: &Fixture<'_>) -> AuthoringResult<Value> {
    use commands::release::review::accept::{
        collection,
        work::{Step, plan},
    };
    let ctx = commands::release::review::Context {
        creator: &v["creator"],
        rules_revision: &v["rulesRevision"],
        activation: v["activation"] == true,
        destinations: &[],
    };
    let id = v["workStep"].as_str().unwrap();
    let at = v["at"].as_str().unwrap();
    let step = if v["gallery"] == true {
        match collection::plan(view, id, at, ctx, view)? {
            collection::Step::Work(step) => step,
            collection::Step::Publish(tx) => {
                return Ok(json!({
                    "collection":tx.collection,"organization":tx.organization,"preview":tx.preview,
                    "checkpoint":tx.checkpoint,"writes":[{"draft":tx.draft},{"release":tx.release}]
                }));
            }
        }
    } else {
        plan(view, id, at, ctx, view)?
    };
    Ok(match step {
        Step::Idle => json!({"writes":[]}),
        Step::Finish { release, draft } => {
            json!({"writes":[{"release":release},{"draft":draft}]})
        }
        Step::NeedsReview { release } => json!({"writes":[{"release":release}]}),
        Step::Publish(tx) => {
            json!({"work":tx.work,"output":tx.output,"full":tx.full,"previous":tx.previous,
            "writes":[{"release":tx.release}]})
        }
    })
}

fn accept(
    v: &Value,
    view: &Fixture<'_>,
    request: &commands::http::Request,
) -> AuthoringResult<Value> {
    use commands::release::review::accept::{Admission, plan};
    let ctx = commands::release::review::Context {
        creator: &v["creator"],
        rules_revision: &v["rulesRevision"],
        activation: v["activation"] == true,
        destinations: v["destinations"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    };
    Ok(
        match plan(view, request, v["at"].as_str().unwrap(), ctx, view)? {
            Admission::Commit(tx) => json!({"run":tx.release["id"], "writes":[
            {"receipt":tx.receipt,"operation":tx.operation},
            {"release":tx.release},{"draft":tx.draft}]}),
            Admission::Replay { release_id } => json!({"run":release_id,"writes":[]}),
        },
    )
}

fn web(v: &Value) -> Value {
    use commands::http::{Plan, Session, plan, select};
    let view = Fixture(v);
    let Some(selected) = select(v["method"].as_str().unwrap(), v["path"].as_str().unwrap()) else {
        return json!({"handled":false});
    };
    let session = match v["session"].as_str() {
        Some("customer") => Session::Customer,
        Some("expired") => Session::Invalid,
        Some("other") => Session::Creator("unrelated"),
        _ => Session::Creator("owner"),
    };
    let body = v["payload"].as_str().unwrap_or_default().as_bytes();
    let parsed = selected.parse(session, v["query"].as_str(), body, 32768);
    if v["workStep"].is_string() {
        return match work_step(v, &view) {
            Ok(step) => step,
            Err(e) => json!({"reply":selected.reply(Err(e)), "writes":[]}),
        };
    }
    if v["releaseAcceptance"] == true {
        return match parsed.and_then(|request| accept(v, &view, &request)) {
            Ok(output) => output,
            Err(e) => json!({"reply":selected.reply(Err(e)), "writes":[]}),
        };
    }
    if v["nativeReview"] == true {
        return match parsed.and_then(|request| native_review(v, &view, &request)) {
            Ok(tx) => {
                json!({"reply":selected.reply(Ok(tx.response)),"writes":[{"draft":tx.draft},{"release":tx.release}]})
            }
            Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        };
    }
    let outcome = parsed.and_then(|request| {
        plan(
            &view,
            &request,
            v["nonce"].as_str().unwrap_or("fresh"),
            v["at"].as_str().unwrap_or("2026-11-14T00:00:00.000Z"),
        )
    });
    match outcome {
        Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        Ok(Plan::Announcement(request)) => match announce(v, *request) {
            Ok((body, writes, trace)) => {
                json!({"reply":selected.reply(Ok(body)),"writes":writes,"trace":trace})
            }
            Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        },
        Ok(Plan::ReviewMedia(read)) => match review_media(v, read) {
            Ok(reply) => json!({"reply":reply,"writes":[]}),
            Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        },
        Ok(Plan::Previews(plan)) => match plan.next(
            &view,
            &view,
            v["at"].as_str().unwrap_or("2026-11-14T00:00:00.000Z"),
        ) {
            Ok(step) => json!({"preview":step}),
            Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        },
        Ok(Plan::Control(control)) => json!({"control":control}),
        Ok(Plan::Ready(tx)) => json!({"reply":selected.reply(Ok(tx.result)),"writes":tx.writes}),
        Ok(Plan::Recover {
            transaction,
            draft_id,
            operation_id,
        }) => json!({"recover":draft_id,"operation":operation_id,"transaction":transaction}),
        Ok(Plan::DescribeUpload(tx)) => json!({"descriptor":tx}),
        Ok(Plan::Restore(mut cursor)) => match cursor.next(&view, "2026-11-14T00:00:00.000Z") {
            Ok(commands::archive::Step::Commit(tx)) => json!({"restore":tx}),
            Ok(commands::archive::Step::Finished(result)) => {
                json!({"reply":selected.reply(Ok(result)),"writes":[]})
            }
            Err(e) => json!({"reply":selected.reply(Err(e)),"writes":[]}),
        },
        Ok(Plan::ApplyChanges(plan)) => json!({"reply":selected.reply(Ok(plan.transaction.result)),
            "writes":plan.transaction.writes,"canonical":plan.canonical}),
        Ok(Plan::ReleaseReview) => json!({"releaseReview":true}),
        Ok(Plan::AcceptRelease) => json!({"releaseAcceptance":true}),
    }
}

fn authoring(v: &Value, action: &str) -> Value {
    if action == "http" {
        return web(v);
    }
    let view = Fixture(v);
    if action == "fullRepresentation" {
        return match commands::representations::full(
            &view,
            &view,
            &v["reference"],
            v["protected"] == true,
        ) {
            Ok(output) => json!({"output":output}),
            Err(e) => json!({"code":e.code,"message":e.message,"status":e.status}),
        };
    }
    if action == "acknowledgeCleanup" {
        return match commands::release::acknowledge_cleanup(&view, &v["pending"]) {
            Ok(next) => json!({"release":next}),
            Err(e) => json!({"code":e.code}),
        };
    }
    let id = v["id"].as_str().unwrap();
    let request = commands::Edit {
        id,
        expected_revision: v["expectedRevision"].as_u64().unwrap_or(0),
    };
    if action == "review" {
        return match commands::review_save(
            &view,
            request,
            v["reviewId"].as_str().unwrap(),
            "2026-11-14T00:00:00.000Z",
        ) {
            Ok(tx) => json!(tx),
            Err(e) => json!({"failure":e}),
        };
    }
    let project = match action {
        "presets" => Some(commands::presets(&view).map(Value::Array)),
        "versions" => Some(commands::versions(&view, id).map(Value::Array)),
        "detail" => Some(commands::detail(&view, id)),
        "choices" => Some(commands::collection_choices(&view)),
        "standalone" => Some(commands::standalone_images(&view)),
        "contents" => Some(commands::contents(&view, id)),
        _ => None,
    };
    if let Some(result) = project {
        return result.unwrap_or_else(|e| json!({"failure":e}));
    }
    if action == "blockers" {
        return json!(commands::blockers(&v["draft"][id]).unwrap());
    }
    if action == "get" {
        return match commands::get(&view, id) {
            Ok(d) => {
                json!({"draft":d,"inference":commands::inference(&d["entry"],d["objects"].as_array().unwrap())})
            }
            Err(e) => json!({"failure":e}),
        };
    }
    if action == "list" {
        let drafts = v["draft"]
            .as_object()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<Value>>();
        return match commands::summaries(&view, &drafts) {
            Ok(items) => json!({"items":items}),
            Err(e) => json!({"failure":e}),
        };
    }
    let op = v["op"].as_str().unwrap_or("save");
    let setup = match action {
        "capture" => Some(commands::Preset::Capture {
            source: request,
            new_id: v["newId"].as_str().unwrap(),
            input: &v["input"],
        }),
        "change" => Some(commands::Preset::Change {
            preset: request,
            input: &v["input"],
        }),
        "apply" => Some(commands::Preset::Apply {
            target: request,
            id: v["presetId"].as_str().unwrap(),
            reviewed_revision: v["reviewed"].as_u64(),
        }),
        _ => None,
    };
    if let Some(cmd) = setup {
        return match commands::preset(&view, op, "2026-11-14T00:00:00.000Z", cmd) {
            Ok(tx) => json!(tx),
            Err(e) => json!({"failure":e}),
        };
    }
    let action = match action {
        "save" => commands::Action::Save(request),
        "begin" => commands::Action::Begin {
            entry: &v["entry"],
            new_id: id,
        },
        "revise" => commands::Action::Revise(request, &v["patch"]),
        "object" => commands::Action::Object(request, &v["input"]),
        "stage" => commands::Action::StageUpload(request, &v["input"]),
        "complete" => commands::Action::CompleteUpload(request, v["objectId"].as_str().unwrap()),
        "refresh" => commands::Action::Refresh(request),
        "cancel" => commands::Action::Cancel(request),
        _ => panic!("Unexpected test action"),
    };
    match commands::command(&view, op, "2026-11-14T00:00:00.000Z", action) {
        Ok(tx) => json!(tx),
        Err(e) => json!({"failure":e}),
    }
}

fn main() {
    let mut s = String::new();
    io::stdin().read_to_string(&mut s).unwrap();
    let inputs: Vec<Value> = serde_json::from_str(&s).unwrap();
    let replies = inputs
        .iter()
        .map(|v| {
            if let Some(action) = v["action"].as_str() {
                return authoring(v, action);
            }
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
