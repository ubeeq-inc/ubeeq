use super::*;

fn stale_values() -> Error {
    Error::new(
        "stale_revision",
        "The reviewed native values or configuration changed. Request a fresh preview.",
    )
}
fn baseline(snapshot: &Value, field: Field, value: &Value) -> Value {
    json!({"snapshotId":snapshot["id"],"hash":field_hash(field,value),"value":value})
}
fn accept_equivalent(c: &Value, conn: &mut Value, snapshot: &Value) -> Result<()> {
    let native = native_metadata(c);
    for field in selected_fields(&conn["fields"])? {
        let name = field.name();
        let cell = &snapshot["fields"][name];
        let desired = if conn["role"] == "DESTINATION" {
            conn["overrides"].get(name).unwrap_or(&native[name])
        } else {
            &native[name]
        };
        if cell["available"] == true
            && field_hash(field, &cell["value"])
                == field_hash(field, &project_value(field, desired, &conn["endpoint"]))
        {
            conn["baseline"][name] = baseline(snapshot, field, &cell["value"]);
        }
    }
    Ok(())
}
fn validate_review(c: &Value, conn: &Value, p: &Value) -> Result<()> {
    if archived(c) {
        return Err(Error::new(
            "route_paused",
            "Restore the collection before applying metadata changes.",
        ));
    }
    if !is(&p["state"], &["PENDING", "PARTIAL", "BLOCKED"]) {
        return Err(Error::new(
            "stale_revision",
            "Refresh and review this proposal before applying it.",
        ));
    }
    let expected =
        |key: &str, original: &str| p.get(key).filter(|v| !v.is_null()).unwrap_or(&p[original]);
    if conn["revision"] != *expected("executionConfigurationRevision", "configurationRevision")
        || *expected("continuationNativeRevision", "nativeRevision") != revision(c)
        || *expected("continuationNativeHash", "nativeHash") != metadata_hash(&native_metadata(c))
    {
        return Err(stale_values());
    }
    if conn["lifecycle"] != "ACTIVE" && p["configuration"]["role"] != "RELATED" {
        return Err(Error::new("route_paused", "This metadata route is paused."));
    }
    if let Some(config) = p.get("configuration") {
        state::validate_connection(config)?;
        if config["id"] != conn["id"]
            || config["endpoint"]["identity"] != conn["endpoint"]["identity"]
            || config["revision"] != increment(&p["configurationRevision"])?
        {
            return Err(stale_values());
        }
    }
    if !is(&p["direction"], &["COPY", "INCOMING", "OUTGOING"]) {
        return Err(invalid_record());
    }
    Ok(())
}
fn requested(p: &Value, input: &Value) -> Result<Vec<Field>> {
    let all = rows(p, "changes")?
        .iter()
        .map(|ch| Field::parse(string(&ch["field"])?).ok_or_else(invalid_record))
        .collect::<Result<Vec<_>>>()?;
    if let Some(fields) = input.get("fields") {
        let selected = selected_fields(fields)?;
        if selected.iter().any(|field| !all.contains(field)) {
            return Err(Error::invalid(
                "Only fields in the displayed proposal can be approved.",
            ));
        }
        Ok(selected)
    } else {
        Ok(all)
    }
}

fn patch_for(p: &Value, fields: &[Field]) -> Result<Value> {
    let mut patch = json!({});
    for ch in rows(p, "changes")? {
        let f = string(&ch["field"])?;
        if p["outcomes"][f] == "APPLIED" || !fields.iter().any(|key| key.name() == f) {
            continue;
        }
        if !ch["blocked"].is_null() {
            return Err(Error::new(
                "remote_conflict",
                "Resolve the displayed field conflicts before applying this proposal.",
            ));
        }
        patch[f] = ch.get("proposed").ok_or_else(invalid_record)?.clone();
    }
    Ok(patch)
}
fn patch_native(
    c: &Value,
    state: &Value,
    conn: &Value,
    copy: bool,
    patch: &Value,
    at: &str,
) -> Result<Option<Value>> {
    let entries = patch.as_object().ok_or_else(invalid_record)?;
    if entries.is_empty() {
        return Ok(None);
    }
    if copy {
        let fields = entries
            .keys()
            .map(|n| Field::parse(n).ok_or_else(invalid_record))
            .collect::<Result<Vec<_>>>()?;
        assert_editable_metadata(state, &fields)?;
    }
    let mut saved = patch.clone();
    if conn["endpoint"]["kind"] == "platform"
        && let Some(description) = patch["description"].as_str()
    {
        saved["description"] = json!(plain_description_to_rich_text(description));
    }
    let updated = apply_native_metadata(c, &saved, at)?;
    if !patch["cover"].is_null()
        && metadata_hash(&patch["cover"]) != metadata_hash(&native_metadata(c)["cover"])
    {
        return Err(Error::new(
            "unsupported_field",
            "This cover needs an eligible saved asset reference before it can be copied.",
        ));
    }
    Ok(Some(updated))
}
fn known_cover(c: &Value, state: &Value, cover: &Value) -> Result<bool> {
    let digest = metadata_hash(cover);
    let matches = |v: &Value| metadata_hash(v) == digest;
    Ok(matches(&native_metadata(c)["cover"])
        || matches(&c["publicMetadata"]["cover"])
        || state["published"]
            .as_object()
            .ok_or_else(invalid_record)?
            .values()
            .any(|row| matches(&row["values"]["cover"]))
        || rows(state, "snapshots")?.iter().any(|s| {
            let cell = &s["fields"]["cover"];
            cell["available"] == true && matches(&cell["value"])
        }))
}

impl<H: Host> Editor<'_, H> {
    fn publish(&mut self, c: &Value, conn: &Value, patch: &Value) -> Result<()> {
        // This changes the native presentation row only. A read-only
        // adapter has no path to make a remote publication.
        self.host.validate_destination(c, conn)?;
        let identity = string(&conn["endpoint"]["identity"])?;
        let saved = &self.state["published"][identity]["values"];
        let mut values = if !saved.is_null() {
            saved.clone()
        } else if !c["publicMetadata"].is_null() {
            c["publicMetadata"].clone()
        } else {
            native_metadata(c)
        };
        values
            .as_object_mut()
            .ok_or_else(invalid_record)?
            .extend(patch.as_object().ok_or_else(invalid_record)?.clone());
        assert_metadata_patch(&values)?;
        let cover = &patch["cover"];
        match cover["kind"].as_str() {
            Some("asset") => {
                return Err(Error::new(
                    "unsupported_field",
                    "Publishing an asset cover requires the existing asset eligibility adapter. Choose an already published collection cover.",
                ));
            }
            Some("remote") => {
                return Err(Error::new(
                    "unsupported_field",
                    "The native destination cannot publish this remote cover reference safely.",
                ));
            }
            Some("native") if !known_cover(c, &self.state, cover)? => {
                return Err(Error::new(
                    "permission_denied",
                    "Choose an existing eligible cover belonging to this collection.",
                ));
            }
            _ => (),
        }
        self.state["published"][identity] =
            json!({"values":values,"nativeRevision":revision(c),"updatedAt":self.host.now()});
        Ok(())
    }

    fn configure(
        &mut self,
        c: &Value,
        conn: &mut Value,
        p: &mut Value,
        snapshot: Option<&Value>,
    ) -> Result<()> {
        let next = &p["configuration"];
        if next["role"] == "SOURCE" && preview::another_source(&self.state, conn)? {
            return Err(Error::new(
                "stale_revision",
                "Another management source was configured.",
            ));
        }
        self.graph = Some(self.reserve(c, next)?);
        self.supersede(id(conn)?, Some(id(p)?))?;
        // A saved proposal has crossed a JSON boundary. Match assignment
        // onto the current record so an omitted field cannot erase state.
        conn.as_object_mut()
            .ok_or_else(invalid_record)?
            .extend(next.as_object().ok_or_else(invalid_record)?.clone());
        if let Some(snapshot) = snapshot {
            p["executionConfigurationRevision"] = conn["revision"].clone();
            if conn["role"] == "DESTINATION" {
                for f in selected_fields(&conn["fields"])? {
                    let cell = &snapshot["fields"][f.name()];
                    if cell["available"] == true {
                        conn["baseline"][f.name()] = baseline(snapshot, f, &cell["value"]);
                    }
                }
            }
        }
        Ok(())
    }

    fn configuration_only(
        &mut self,
        c: &Value,
        actor: &str,
        indices: (usize, usize),
        conn: Value,
        mut proposal: Value,
        reason: &str,
    ) -> Result<Option<Value>> {
        proposal["state"] = json!("APPLIED");
        proposal["appliedAt"] = json!(self.host.now());
        self.audit(
            c,
            actor,
            "metadata.configuration.saved",
            Some(id(&conn)?),
            Some(id(&proposal)?),
            Some(reason),
        )?;
        self.state["connections"][indices.0] = conn;
        self.state["proposals"][indices.1] = proposal;
        Ok(None)
    }
    pub(super) fn apply(
        &mut self,
        c: &Value,
        j: usize,
        actor: &str,
        input: &Value,
    ) -> Result<Option<Value>> {
        let mut p = self.state["proposals"][j].clone();
        if !is(&p["state"], &["PENDING", "PARTIAL", "BLOCKED"]) {
            return Err(Error::new(
                "stale_revision",
                "Refresh and review this proposal before applying it.",
            ));
        }
        let i = self.connection_index(&p["connectionId"])?;
        let mut conn = self.state["connections"][i].clone();
        validate_review(c, &conn, &p)?;
        self.authorize(actor)?;
        if p["configuration"]["role"] == "RELATED" {
            self.configure(c, &mut conn, &mut p, None)?;
            conn["activated"] = json!(false);
            return self.configuration_only(
                c,
                actor,
                (i, j),
                conn,
                p,
                "Managed here; relationship retained without remote writes.",
            );
        }
        let Observation {
            snapshot,
            capabilities,
        } = self.observe(c, i, actor, true)?;
        conn = self.state["connections"][i].clone();
        if capabilities["revision"] != p["capabilityRevision"]
            || state::changed(&p, &snapshot, true)?
        {
            return Err(Error::new(
                "stale_revision",
                "The observed metadata or adapter capabilities changed. Review a new proposal.",
            ));
        }
        let fields = requested(&p, input)?;
        if p["configuration"].is_object() && p["executionConfigurationRevision"].is_null() {
            self.configure(c, &mut conn, &mut p, Some(&snapshot))?;
            if input["applyInitial"] != true && !rows(&p, "changes")?.is_empty() {
                if input["activate"] == true && conn["policy"] == "AUTOMATIC" {
                    return Err(Error::invalid(
                        "Apply the displayed initial changes before enabling Automatic updates.",
                    ));
                }
                return self.configuration_only(
                    c,
                    actor,
                    (i, j),
                    conn,
                    p,
                    "Initial differences remain unapplied.",
                );
            }
        }
        let copy = p["direction"] == "COPY";
        if conn["role"] == "RELATED" && !copy {
            return Err(Error::invalid(
                "Related only connections do not apply updates.",
            ));
        }
        let outgoing = p["direction"] == "OUTGOING";
        if !copy
            && ((outgoing && conn["role"] != "DESTINATION")
                || (!outgoing && conn["role"] != "SOURCE"))
        {
            return Err(stale_values());
        }
        let patch = patch_for(&p, &fields)?;
        let updated = if outgoing {
            self.publish(c, &conn, &patch)?;
            None
        } else {
            patch_native(c, &self.state, &conn, copy, &patch, &self.host.now())?
        };
        let working = updated.as_ref().unwrap_or(c);
        for (f, v) in patch.as_object().ok_or_else(invalid_record)? {
            if !copy {
                conn["baseline"][f] =
                    baseline(&snapshot, Field::parse(f).ok_or_else(invalid_record)?, v);
            }
            p["outcomes"][f] = json!("APPLIED");
            clear(&mut conn["rejected"], f);
        }
        if !copy {
            accept_equivalent(working, &mut conn, &snapshot)?;
        }
        let complete = rows(&p, "changes")?.iter().all(|ch| {
            ch["field"]
                .as_str()
                .is_some_and(|f| p["outcomes"][f] == "APPLIED")
        });
        let status = if complete { "APPLIED" } else { "PARTIAL" };
        p["state"] = json!(status);
        p["attempts"] = json!(increment(&p["attempts"])?);
        p["appliedAt"] = json!(self.host.now());
        conn["lastAppliedAt"] = p["appliedAt"].clone();
        conn["activated"] = json!(
            conn["role"] != "RELATED"
                && complete
                && (input["activate"] == true
                    || conn["activated"] == true
                    || conn["policy"] != "AUTOMATIC")
        );
        list(&mut self.state, "executions")?.push(json!({
            "id":self.host.create_id(),"proposalId":p["id"],"connectionId":conn["id"],
            "idempotencyKey":p["idempotencyKey"],"attempt":p["attempts"],"at":p["appliedAt"],
            "state":status,"outcomes":p["outcomes"],"nativeRevision":revision(working)
        }));
        if updated.is_some() {
            p["continuationNativeRevision"] = json!(revision(working));
            p["continuationNativeHash"] = json!(metadata_hash(&native_metadata(working)));
        }
        let event = if outgoing {
            "metadata.destination.applied"
        } else {
            "metadata.native.accepted"
        };
        self.audit(
            working,
            actor,
            event,
            Some(id(&conn)?),
            Some(id(&p)?),
            Some(status),
        )?;
        self.state["connections"][i] = conn.clone();
        self.state["proposals"][j] = p;
        if updated.is_some() {
            self.accepted(working, actor)?;
            if conn["role"] == "SOURCE"
                && conn["activated"] == true
                && conn["policy"] == "APPROVAL_REQUIRED"
            {
                let remaining = plan_metadata(
                    self.host,
                    working,
                    &conn,
                    &snapshot,
                    &capabilities,
                    actor,
                    Direction::Incoming,
                )?;
                if !rows(&remaining, "changes")?.is_empty() {
                    self.add_proposal(remaining)?;
                }
            }
        }
        Ok(updated)
    }

    /// Observe a configured destination only for an accepted native change.
    /// Applying an outgoing proposal cannot initiate another native edit.
    pub(super) fn accepted(&mut self, c: &Value, actor: &str) -> Result<()> {
        if !self.host.enabled() {
            return Ok(());
        }
        for i in 0..rows(&self.state, "connections")?.len() {
            let conn = &self.state["connections"][i];
            if conn["role"] != "DESTINATION"
                || conn["lifecycle"] != "ACTIVE"
                || conn["activated"] != true
                || conn["policy"] == "ON_REQUEST"
            {
                continue;
            }
            let owner = string(&conn["actorId"])?.to_owned();
            if !self.host.can_manage(&owner) {
                self.state["connections"][i]["lifecycle"] = json!("PAUSED");
                self.state["connections"][i]["attention"] =
                    json!("The authorizing creator no longer has publishing permission.");
                continue;
            }
            self.actors.insert(owner.clone());
            let result = self
                .observe(c, i, &owner, false)
                .and_then(|obs| self.evaluate(c, i, actor, &obs));
            if let Err(e) = result {
                let conn = &mut self.state["connections"][i];
                conn["attention"] = json!(e.message);
                let key = id(conn)?.to_owned();
                self.audit(
                    c,
                    actor,
                    "metadata.destination.blocked",
                    Some(&key),
                    None,
                    Some("Review required."),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn evaluate(
        &mut self,
        c: &Value,
        i: usize,
        actor: &str,
        obs: &Observation,
    ) -> Result<Option<Value>> {
        let conn = self.state["connections"][i].clone();
        if conn["role"] == "RELATED"
            || conn["policy"] == "ON_REQUEST"
            || conn["activated"] != true
            || conn["lifecycle"] != "ACTIVE"
        {
            return Ok(None);
        }
        let p = plan_metadata(
            self.host,
            c,
            &conn,
            &obs.snapshot,
            &obs.capabilities,
            actor,
            Direction::for_connection(&conn),
        )?;
        let j = self.add_proposal(p)?;
        let current = &self.state["proposals"][j];
        if rows(current, "changes")?.is_empty() {
            accept_equivalent(c, &mut self.state["connections"][i], &obs.snapshot)?;
            self.state["proposals"][j]["state"] = json!("APPLIED");
            return Ok(None);
        }
        if conn["policy"] == "AUTOMATIC"
            && obs.capabilities["automatic"] == true
            && current["state"] == "PENDING"
        {
            return self.apply(c, j, string(&conn["actorId"])?, &json!({}));
        }
        Ok(None)
    }
}
