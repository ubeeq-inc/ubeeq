use super::*;

pub fn latest_snapshot<'a>(state: &'a Value, connection: &Value) -> Option<&'a Value> {
    let target = connection["latestSnapshotId"].as_str()?;
    state["snapshots"]
        .as_array()?
        .iter()
        .find(|s| s["id"] == target)
}
pub fn unavailable_capabilities(reason: &str) -> Value {
    let mut fields = json!({});
    for f in FIELDS {
        fields[f.name()] = json!({"readable":false,"writable":false,"clearable":false});
    }
    json!({"revision":metadata_hash(&json!(reason)),"fields":fields,"automatic":false,"reason":reason,
        "freshnessMs":0,"conditionalWrite":false,"emptyCreation":false})
}

pub(super) fn validate_connection(conn: &Value) -> Result<()> {
    id(conn)?;
    string(&conn["endpoint"]["identity"])?;
    string(&conn["actorId"])?;
    if !is(&conn["role"], &["RELATED", "SOURCE", "DESTINATION"])
        || !is(&conn["lifecycle"], &["ACTIVE", "DETACHED", "PAUSED"])
        || !conn["fields"].is_array()
        || !conn["overrides"].is_object()
        || !conn["baseline"].is_object()
        || !conn["rejected"].is_object()
        || !conn["revision"].is_u64()
        || !conn["activated"].is_boolean()
    {
        return Err(invalid_record());
    }
    if conn["role"] != "RELATED" {
        selected_fields(&conn["fields"])?;
    }
    Ok(())
}
pub(super) fn validate_state(state: &Value) -> Result<()> {
    for key in [
        "connections",
        "snapshots",
        "proposals",
        "provenance",
        "audit",
        "executions",
        "commands",
    ] {
        if rows(state, key)?.iter().any(|v| !v.is_object()) {
            return Err(invalid_record());
        }
    }
    if !state["published"].is_object()
        || !state["revision"].is_u64()
        || !state["initialized"].is_boolean()
    {
        return Err(invalid_record());
    }
    for key in ["connections", "proposals"] {
        let mut seen = BTreeSet::new();
        for v in rows(state, key)? {
            if !seen.insert(id(v)?) {
                return Err(invalid_record());
            }
            if key == "connections" {
                validate_connection(v)?;
            } else if !v["outcomes"].is_object()
                || !v["changes"].is_array()
                || !v["attempts"].is_u64()
            {
                return Err(invalid_record());
            }
        }
    }
    Ok(())
}

pub(super) fn validate_observation(endpoint: &Value, obs: &Observation) -> Result<()> {
    let snapshot = &obs.snapshot;
    id(snapshot)?;
    if snapshot["endpointIdentity"] != endpoint["identity"]
        || !obs.capabilities["revision"].is_string()
    {
        return Err(invalid_record());
    }
    for field in FIELDS {
        let key = field.name();
        let cell = &snapshot["fields"][key];
        match cell["available"].as_bool() {
            Some(true)
                if cell.get("value").is_some()
                    && snapshot["hashes"][key] == field_hash(field, &cell["value"]) => {}
            Some(false) if snapshot["hashes"].get(key).is_none() => (),
            _ => return Err(invalid_record()),
        }
    }

    Ok(())
}

pub(super) fn changed(p: &Value, snapshot: &Value, only_remaining: bool) -> Result<bool> {
    for change in rows(p, "changes")? {
        let field = string(&change["field"])?;
        if Field::parse(field).is_none() || !change["observedHash"].is_string() {
            return Err(invalid_record());
        }
        if (!only_remaining || p["outcomes"][field] != "APPLIED")
            && snapshot["hashes"][field] != change["observedHash"]
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<H: Host> Editor<'_, H> {
    pub(super) fn connection_index(&self, key: &Value) -> Result<usize> {
        rows(&self.state, "connections")?
            .iter()
            .position(|r| r["id"] == *key && r["lifecycle"] != "DETACHED")
            .ok_or_else(|| Error::invalid("Choose an existing metadata relationship."))
    }

    pub(super) fn audit(
        &mut self,
        c: &Value,
        actor: &str,
        event: &str,
        connection: Option<&str>,
        proposal: Option<&str>,
        outcome: Option<&str>,
    ) -> Result<()> {
        let mut entry = json!({"id":self.host.create_id(),"actorId":actor,"event":event,
            "at":self.host.now(),"nativeRevision":revision(c)});
        set_optional(&mut entry, "connectionId", connection);
        set_optional(&mut entry, "proposalId", proposal);
        set_optional(&mut entry, "outcome", outcome);
        list(&mut self.state, "audit")?.push(entry);
        Ok(())
    }

    pub(super) fn related(&mut self, endpoint: Value, actor: &str, legacy: bool) -> Result<usize> {
        let identity = string(&endpoint["identity"])?;
        let all = list(&mut self.state, "connections")?;
        if let Some(i) = all
            .iter()
            .position(|r| r["endpoint"]["identity"] == identity && r["lifecycle"] != "DETACHED")
        {
            return Ok(i);
        }
        let id = self.host.create_id();
        if id.is_empty() || all.iter().any(|v| v["id"] == id) {
            return Err(invalid_record());
        }
        let mut item = json!({"id":id,"endpoint":endpoint,"role":"RELATED","revision":1,"lifecycle":"ACTIVE",
            "fields":[],"overrides":{},"baseline":{},"rejected":{},"actorId":actor,"createdAt":self.host.now(),"activated":false});
        if legacy {
            item["attention"] =
                json!("Setup required. Existing collection-content controls remain separate.");
        }
        all.push(item);
        Ok(all.len() - 1)
    }

    pub(super) fn initialize_publications(
        &mut self,
        c: &Value,
        identities: Vec<String>,
    ) -> Result<()> {
        if self.state["initialized"] != true {
            let values = if c["publicMetadata"].is_null() {
                native_metadata(c)
            } else {
                c["publicMetadata"].clone()
            };
            for identity in identities {
                if identity.is_empty() {
                    return Err(invalid_record());
                }
                self.state["published"][identity] = json!({"values":values,"nativeRevision":revision(c),"updatedAt":self.host.now()});
            }
            self.state["initialized"] = json!(true);
        }
        Ok(())
    }

    pub(super) fn migrate(&mut self, c: &Value, actor: &str) -> Result<()> {
        if self.state["legacyMigrated"] == true {
            return Ok(());
        }
        let legacy = self.host.legacy(c)?;
        for endpoint in legacy.endpoints {
            self.related(endpoint, actor, true)?;
        }
        self.initialize_publications(c, legacy.publication_identities)?;
        self.audit(
            c,
            actor,
            "metadata.legacy.relationships.recorded",
            None,
            None,
            Some("Related only; no automation or import provenance inferred."),
        )?;
        self.state["legacyMigrated"] = json!(true);
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        c: &Value,
        i: usize,
        actor: &str,
        clear_attention: bool,
    ) -> Result<Observation> {
        let endpoint = &self.state["connections"][i]["endpoint"];
        let obs = self.host.read(c, &self.state, actor, endpoint)?;
        validate_observation(endpoint, &obs)?;
        let snapshot = &obs.snapshot;
        let sid = id(snapshot)?;
        let history = list(&mut self.state, "snapshots")?;
        if history.iter().any(|s| s["id"] == sid && s != snapshot) {
            return Err(invalid_record());
        }
        history.push(snapshot.clone());
        let conn = &mut self.state["connections"][i];
        conn["latestSnapshotId"] = json!(sid);
        if clear_attention {
            clear(conn, "attention");
        }
        let connection = conn["id"].clone();
        for p in list(&mut self.state, "proposals")? {
            if p["connectionId"] == connection
                && is(&p["state"], &["PENDING", "BLOCKED", "QUEUED"])
                && changed(p, snapshot, false)?
            {
                p["state"] = json!("SUPERSEDED");
            }
        }
        Ok(obs)
    }

    pub(super) fn add_proposal(&mut self, next: Value) -> Result<usize> {
        let hash = metadata_hash(&next["changes"]);
        let matches = |p: &Value| {
            p["connectionId"] == next["connectionId"]
                && p["direction"] == next["direction"]
                && p["configuration"].is_object() == next["configuration"].is_object()
        };
        let proposals = list(&mut self.state, "proposals")?;
        if let Some(i) = proposals.iter().position(|p| {
            matches(p)
                && p["configurationRevision"] == next["configurationRevision"]
                && p["nativeRevision"] == next["nativeRevision"]
                && is(&p["state"], &["PENDING", "BLOCKED"])
                && metadata_hash(&p["changes"]) == hash
        }) {
            return Ok(i);
        }
        if proposals.iter().any(|p| p["id"] == next["id"]) {
            return Err(invalid_record());
        }
        for p in proposals.iter_mut() {
            if matches(p) && is(&p["state"], &["PENDING", "BLOCKED", "QUEUED"]) {
                p["state"] = json!("SUPERSEDED");
            }
        }
        proposals.push(next);
        Ok(proposals.len() - 1)
    }

    pub(super) fn supersede(&mut self, connection: &str, except: Option<&str>) -> Result<()> {
        for p in list(&mut self.state, "proposals")? {
            if p["connectionId"] != connection || except.is_some_and(|k| p["id"] == k) {
                continue;
            }
            if is(&p["state"], &["PENDING", "BLOCKED", "QUEUED", "PARTIAL"])
                || except.is_none() && p["state"] == "RUNNING"
            {
                p["state"] = json!("SUPERSEDED");
            }
        }
        Ok(())
    }
}
