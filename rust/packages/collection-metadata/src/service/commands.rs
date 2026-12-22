use super::*;

/// Execute one command against an authenticated private snapshot. The
/// caller must discard failed plans, retain replay evidence and commit
/// the collection, graph and metadata state together.
pub fn execute(
    host: &mut impl Host,
    c: &Value,
    state: &Value,
    graph: &Value,
    actor: &str,
    operation: &str,
    body: &Value,
) -> Result<Plan> {
    let mut editor = Editor::start(host, c, state, graph, actor)?;
    editor.migrate(c, actor)?;
    let mut updated = None;
    let mut result_id = None;
    match operation {
        "initialize" => {}
        "relate" => {
            let endpoint = editor
                .host
                .endpoints(c, actor)?
                .into_iter()
                .find(|e| e["identity"].is_string() && e["identity"] == body["endpointIdentity"])
                .ok_or_else(|| {
                    Error::new(
                        "permission_denied",
                        "Choose an authorized existing collection.",
                    )
                })?;
            let i = editor.related(endpoint, actor, false)?;
            editor.observe(c, i, actor, true)?;
            let key = id(&editor.state["connections"][i])?.to_owned();
            editor.audit(c, actor, "metadata.related", Some(&key), None, None)?;
            result_id = Some(key);
        }
        "refresh" => {
            let i = editor.connection_index(&body["connectionId"])?;
            let result = editor
                .observe(c, i, actor, true)
                .and_then(|obs| editor.evaluate(c, i, actor, &obs));
            match result {
                Ok(value) => updated = value,
                Err(e) => editor.block(i, e)?,
            }
            let conn = editor.state["connections"][i].clone();
            editor.audit(
                c,
                actor,
                "metadata.observed",
                Some(id(&conn)?),
                None,
                conn["attention"].as_str(),
            )?;
        }
        "configure-preview" | "propose" | "copy-preview" => {
            let i = editor.connection_index(&body["connectionId"])?;
            let (j, event) = if operation == "configure-preview" {
                (
                    editor.preview(c, i, body, actor)?,
                    "metadata.configuration.previewed",
                )
            } else {
                (
                    editor.propose(c, i, body, actor, operation == "copy-preview")?,
                    "metadata.proposal.requested",
                )
            };
            let pid = id(&editor.state["proposals"][j])?.to_owned();
            editor.audit(
                c,
                actor,
                event,
                Some(string(&body["connectionId"])?),
                Some(&pid),
                None,
            )?;
            result_id = Some(pid);
        }
        "apply" => {
            let j = rows(&editor.state, "proposals")?
                .iter()
                .position(|p| p["id"] == body["proposalId"])
                .ok_or_else(|| Error::invalid("Choose an existing proposal."))?;
            updated = editor.apply(c, j, actor, body)?;
            result_id = Some(string(&body["proposalId"])?.to_owned());
        }
        "reject" => editor.reject(c, actor, body)?,
        "pause" | "detach" | "resume" => {
            let i = editor.connection_index(&body["connectionId"])?;
            result_id = editor.change_lifecycle(c, i, actor, operation)?;
        }
        _ => return Err(Error::invalid("Unknown metadata operation.")),
    }
    editor.finish(updated, result_id)
}

impl<H: Host> Editor<'_, H> {
    fn block(&mut self, i: usize, e: Error) -> Result<()> {
        let conn = &mut self.state["connections"][i];
        conn["lifecycle"] = json!("PAUSED");
        conn["activated"] = json!(false);
        conn["revision"] = json!(increment(&conn["revision"])?);
        conn["attention"] = json!(e.message);
        let key = conn["id"].clone();
        for p in list(&mut self.state, "proposals")? {
            if p["connectionId"] == key && is(&p["state"], &["PENDING", "QUEUED", "RUNNING"]) {
                p["state"] = json!("BLOCKED");
            }
        }
        Ok(())
    }

    fn reject(&mut self, c: &Value, actor: &str, body: &Value) -> Result<()> {
        let j = rows(&self.state, "proposals")?
            .iter()
            .position(|p| {
                p["id"] == body["proposalId"] && is(&p["state"], &["PENDING", "BLOCKED", "PARTIAL"])
            })
            .ok_or_else(|| {
                Error::new(
                    "stale_revision",
                    "This proposal is no longer awaiting review.",
                )
            })?;
        let proposal = self.state["proposals"][j].clone();
        let i = self.connection_index(&proposal["connectionId"])?;
        let conn = &mut self.state["connections"][i];
        for change in rows(&proposal, "changes")? {
            let field = Field::parse(string(&change["field"])?).ok_or_else(invalid_record)?;
            conn["rejected"][field.name()] = json!(metadata_hash(&json!([
                change["observedHash"],
                field_hash(field, &change["proposed"])
            ])));
        }
        self.state["proposals"][j]["state"] = json!("REJECTED");
        self.audit(
            c,
            actor,
            "metadata.proposal.rejected",
            Some(string(&proposal["connectionId"])?),
            Some(id(&proposal)?),
            None,
        )
    }

    fn change_lifecycle(
        &mut self,
        c: &Value,
        i: usize,
        actor: &str,
        operation: &str,
    ) -> Result<Option<String>> {
        let mut conn = self.state["connections"][i].clone();
        conn["lifecycle"] = json!(match operation {
            "detach" => "DETACHED",
            "pause" => "PAUSED",
            "resume" => "ACTIVE",
            _ => return Err(invalid_record()),
        });
        conn["activated"] = json!(false);
        conn["revision"] = json!(increment(&conn["revision"])?);
        let key = id(&conn)?.to_owned();
        self.supersede(&key, None)?;
        self.graph = Some(self.reserve(c, &conn)?);
        self.state["connections"][i] = conn;
        let mut result = None;
        if operation == "resume" {
            let obs = self.observe(c, i, actor, true)?;
            let updated = &self.state["connections"][i];
            if updated["role"] != "RELATED" {
                let proposal = plan_metadata(
                    self.host,
                    c,
                    updated,
                    &obs.snapshot,
                    &obs.capabilities,
                    actor,
                    Direction::for_connection(updated),
                )?;
                let j = self.add_proposal(proposal)?;
                result = Some(id(&self.state["proposals"][j])?.to_owned());
            }
        }
        self.audit(
            c,
            actor,
            &format!("metadata.connection.{operation}"),
            Some(&key),
            None,
            None,
        )?;
        Ok(result)
    }
}
