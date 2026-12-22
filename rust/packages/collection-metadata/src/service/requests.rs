//! The command ID, expected revisions and proposed mutation are separate.
//! Replays consult the retained receipt before comparing working revisions.
use super::*;

pub(super) fn now_ms(host: &impl Host) -> Result<i64> {
    ubeeq_ecmascript_date::parse(&host.now(), &ubeeq_ecmascript_date::Utc)
        .map(|t| t as i64)
        .ok_or_else(invalid_record)
}

pub fn response_status(error: &Error) -> u16 {
    match error.code {
        "permission_denied" => 403,
        "invalid_request" | "unsupported_field" | "unavailable_value" => 400,
        _ => 409,
    }
}

pub(super) fn key<'a>(header: Option<&'a str>, body: &'a Value) -> Result<&'a str> {
    header
        .filter(|s| !s.is_empty())
        .or_else(|| body["idempotencyKey"].as_str())
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 200)
        .ok_or_else(|| Error::invalid("An idempotency key is required."))
}

pub(super) fn require(host: &impl Host, c: &Value, actor: &str) -> Result<()> {
    if !host.enabled() {
        return Err(Error::new(
            "unsupported_field",
            "Collection metadata management is not enabled.",
        ));
    }
    if host.tenant().is_empty()
        || host.creator().is_empty()
        || host.cell().is_empty()
        || c["tenantId"] != host.tenant()
        || c["creatorId"] != host.creator()
        || c.get("cellId").is_some_and(|v| v != host.cell())
        || c["status"] == "deleted"
        || c["collectionId"].as_str().is_none_or(str::is_empty)
    {
        return Err(Error::new(
            "permission_denied",
            "This collection is unavailable.",
        ));
    }
    if actor.is_empty() || !host.can_manage(actor) {
        return Err(denied());
    }
    Ok(())
}

/// Normalized command envelope. Do not log the private body.
pub struct Request {
    operation: String,
    key: String,
    hash: String,
    body: Value,
    expected: Value,
    native: Value,
}
pub enum Decision {
    Replay { result_id: Option<String> },
    Commit(Box<Plan>),
}

pub(super) fn find<'a>(state: &'a Value, key: &str) -> Result<Option<&'a Value>> {
    let mut matches = rows(state, "commands")?
        .iter()
        .filter(|row| row["id"] == key);
    let record = matches.next();
    if matches.next().is_some() {
        return Err(invalid_record());
    }
    Ok(record)
}
pub(super) fn receipt(value: &Value, actor: &str) -> Result<()> {
    // A historical row has no actor field. A newer, actor-bound receipt
    // must never be treated as public just because the legacy shape exists.
    if value.get("actorId").is_some_and(|id| id != actor) {
        return Err(denied());
    }
    Ok(())
}

impl Request {
    pub fn parse(operation: &str, header: Option<&str>, body: &Value) -> Result<Self> {
        let command = key(header, body)?.to_owned();
        let mut data = if body.is_null() {
            json!({})
        } else {
            body.clone()
        };
        let fields = data
            .as_object_mut()
            .ok_or_else(|| Error::invalid("Choose a metadata command."))?;
        fields.remove("idempotencyKey");
        let expected = fields.remove("expectedRevision").unwrap_or_default();
        let native = fields.remove("expectedNativeRevision").unwrap_or_default();
        Ok(Self {
            operation: operation.into(),
            key: command,
            hash: metadata_hash(&json!([operation, data])),
            body: data,
            expected,
            native,
        })
    }

    /// Require a current scoped read even to return an existing receipt.
    /// The host must guard the lease, all readers, actor and expected
    /// versions until the proposed writes are durably committed.
    pub fn decide(
        &self,
        host: &mut impl Host,
        c: &Value,
        state: &Value,
        graph: &Value,
        actor: &str,
    ) -> Result<Decision> {
        require(host, c, actor)?;
        state::validate_state(state)?;
        if let Some(previous) = find(state, &self.key)? {
            receipt(previous, actor)?;
            if previous["hash"] != self.hash {
                return Err(Error::invalid(
                    "This idempotency key was used for another command.",
                ));
            }
            return Ok(Decision::Replay {
                result_id: previous["resultId"].as_str().map(str::to_owned),
            });
        }
        if self.expected != state["revision"] || self.native != revision(c) {
            return Err(Error::new(
                "stale_revision",
                "Collection metadata changed. Refresh before retrying.",
            ));
        }
        let mut plan = execute(host, c, state, graph, actor, &self.operation, &self.body)?;
        let mut saved = json!({"id":self.key,"hash":self.hash,"actorId":actor});
        set_optional(&mut saved, "resultId", plan.result_id.as_deref());
        list(&mut plan.state, "commands")?.push(saved);
        plan.state["revision"] = json!(increment(&state["revision"])?);
        Ok(Decision::Commit(Box::new(plan)))
    }

    /// Persist a blocked approval only from a fresh read. This is a second
    /// conditional plan. It never commits a partly evaluated configuration.
    pub fn blocked(
        &self,
        host: &mut impl Host,
        c: &Value,
        state: &Value,
        actor: &str,
        error: &Error,
    ) -> Result<Option<Plan>> {
        if self.operation != "apply"
            || !matches!(
                error.code,
                "stale_revision"
                    | "remote_conflict"
                    | "unsupported_field"
                    | "unavailable_value"
                    | "route_paused"
            )
        {
            return Ok(None);
        }
        require(host, c, actor)?;
        state::validate_state(state)?;
        if find(state, &self.key)?.is_some() {
            return Ok(None);
        }
        let mut next = state.clone();
        let Some(p) = list(&mut next, "proposals")?.iter_mut().find(|p| {
            p["id"] == self.body["proposalId"]
                && is(&p["state"], &["PENDING", "PARTIAL", "BLOCKED"])
        }) else {
            return Ok(None);
        };
        p["state"] = json!("BLOCKED");
        p["error"] = json!(error.message);
        p["attempts"] = json!(increment(&p["attempts"])?);
        let id = p["id"].clone();
        let link = p["connectionId"].clone();
        let entry = json!({"id":host.create_id(),"proposalId":id,"connectionId":link,"idempotencyKey":p["idempotencyKey"],
            "attempt":p["attempts"],"at":host.now(),"state":"BLOCKED","outcomes":p["outcomes"],
            "nativeRevision":revision(c),"errorCode":error.code});
        list(&mut next, "executions")?.push(entry);
        list(&mut next,"audit")?.push(json!({"id":host.create_id(),"actorId":actor,"event":"metadata.execution.blocked",
            "at":host.now(),"connectionId":link,"proposalId":id,"nativeRevision":revision(c),"outcome":error.code}));
        next["revision"] = json!(increment(&state["revision"])?);
        Ok(Some(Plan {
            state: next,
            collection: None,
            graph: None,
            expected_graph_revision: None,
            result_id: None,
            authorization_actors: BTreeSet::from([actor.to_owned()]),
        }))
    }
}
