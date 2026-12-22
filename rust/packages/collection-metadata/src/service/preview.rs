use super::*;

pub(super) fn another_source(state: &Value, conn: &Value) -> Result<bool> {
    Ok(rows(state, "connections")?
        .iter()
        .any(|r| r["id"] != conn["id"] && r["role"] == "SOURCE" && r["lifecycle"] != "DETACHED"))
}

impl<H: Host> Editor<'_, H> {
    fn stop_observation(&mut self, i: usize) -> Result<Observation> {
        let conn = &self.state["connections"][i];
        let snapshot = if let Some(old) = latest_snapshot(&self.state, conn) {
            if old["endpointIdentity"] != conn["endpoint"]["identity"] {
                return Err(invalid_record());
            }
            old.clone()
        } else {
            let mut fields = json!({});
            for field in FIELDS {
                fields[field.name()] = json!({"available":false,"reason":"Not checked"});
            }
            let snap = metadata_snapshot(
                self.host,
                string(&conn["endpoint"]["identity"])?,
                &fields,
                None,
            )?;
            list(&mut self.state, "snapshots")?.push(snap.clone());
            snap
        };
        let capabilities =
            unavailable_capabilities("No remote authority is needed to stop metadata management.");
        Ok(Observation {
            snapshot,
            capabilities,
        })
    }

    pub(super) fn preview(
        &mut self,
        c: &Value,
        i: usize,
        input: &Value,
        actor: &str,
    ) -> Result<usize> {
        let role = &input["role"];
        if !is(role, &["RELATED", "SOURCE", "DESTINATION"]) {
            return Err(Error::invalid("Choose a metadata relationship role."));
        }
        let conn = &self.state["connections"][i];
        if role == "SOURCE" && conn["endpoint"]["kind"] == "native-publication" {
            return Err(Error::new(
                "unsupported_field",
                "Manage this native catalogue here. Its own public appearance can be a destination or Related only.",
            ));
        }
        let fields = if role == "RELATED" {
            vec![]
        } else {
            selected_fields(&input["fields"])?
        };
        let policy = if role == "RELATED" {
            None
        } else if input["policy"].is_null() {
            Some("APPROVAL_REQUIRED")
        } else if is(
            &input["policy"],
            &["ON_REQUEST", "APPROVAL_REQUIRED", "AUTOMATIC"],
        ) {
            input["policy"].as_str()
        } else {
            return Err(Error::invalid("Choose a supported update policy."));
        };
        let overrides = if input["overrides"].is_null() {
            json!({})
        } else {
            input["overrides"].clone()
        };
        assert_metadata_patch(&overrides)?;
        if overrides
            .as_object()
            .ok_or_else(invalid_record)?
            .keys()
            .any(|name| role != "DESTINATION" || !fields.iter().any(|f| f.name() == name))
        {
            return Err(Error::invalid(
                "Overrides apply only to selected destination fields.",
            ));
        }
        if role == "SOURCE" && another_source(&self.state, conn)? {
            return Err(Error::invalid(
                "Change the existing management source to Related only before selecting another source.",
            ));
        }
        let Observation {
            snapshot,
            capabilities,
        } = if role == "RELATED" {
            self.stop_observation(i)?
        } else {
            self.observe(c, i, actor, true)?
        };
        if fields.iter().any(|f| {
            let access = &capabilities["fields"][f.name()];
            access["readable"] != true || role == "DESTINATION" && access["writable"] != true
        }) {
            return Err(Error::new(
                "unsupported_field",
                "One or more selected fields are unavailable in this adapter.",
            ));
        }
        if policy == Some("AUTOMATIC") && capabilities["automatic"] != true {
            return Err(Error::new(
                "unsupported_field",
                capabilities["reason"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Automatic updates are unavailable for this adapter."),
            ));
        }
        let connection = &self.state["connections"][i];
        let mut next = connection.clone();
        next["role"] = role.clone();
        next["fields"] = json!(fields.into_iter().map(Field::name).collect::<Vec<_>>());
        set_optional(&mut next, "policy", policy);
        next["overrides"] = overrides;
        next["revision"] = json!(increment(&connection["revision"])?);
        next["lifecycle"] = json!("ACTIVE");
        next["activated"] = json!(false);
        next["baseline"] = json!({});
        next["rejected"] = json!({});
        next["actorId"] = json!(actor);
        next["capabilityRevision"] = capabilities["revision"].clone();
        // Validate writer availability without reserving it during review.
        self.reserve(c, &next)?;
        let mut p = plan_metadata(
            self.host,
            c,
            &next,
            &snapshot,
            &capabilities,
            actor,
            Direction::for_connection(&next),
        )?;
        p["configurationRevision"] = connection["revision"].clone();
        p["configuration"] = next;
        p["state"] = json!("PENDING");
        self.add_proposal(p)
    }

    pub(super) fn propose(
        &mut self,
        c: &Value,
        i: usize,
        input: &Value,
        actor: &str,
        copy: bool,
    ) -> Result<usize> {
        let connection = &mut self.state["connections"][i];
        if !copy && connection["role"] == "RELATED" {
            return Err(Error::invalid(
                "Configure a source or destination, or choose Copy selected metadata here.",
            ));
        }
        if input["reviewAgain"] == true {
            connection["rejected"] = json!({});
        }
        let obs = self.observe(c, i, actor, true)?;
        let mut planned = self.state["connections"][i].clone();
        if copy || !input["fields"].is_null() {
            let fields = selected_fields(&input["fields"])?;
            if !copy {
                let active = selected_fields(&planned["fields"])?;
                if !fields.iter().all(|f| active.contains(f)) {
                    return Err(Error::invalid("Choose fields managed by this route."));
                }
            }
            if copy && assert_editable_metadata(&self.state, &fields).is_err() {
                return Err(Error::invalid(
                    "Make these fields Managed here before copying metadata.",
                ));
            }
            planned["fields"] = json!(fields.into_iter().map(Field::name).collect::<Vec<_>>());
        }
        let direction = if copy {
            Direction::Copy
        } else {
            Direction::for_connection(&planned)
        };
        let p = plan_metadata(
            self.host,
            c,
            &planned,
            &obs.snapshot,
            &obs.capabilities,
            actor,
            direction,
        )?;
        self.add_proposal(p)
    }
}
