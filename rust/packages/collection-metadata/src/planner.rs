use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Incoming,
    Outgoing,
    Copy,
}
impl Direction {
    pub fn for_connection(connection: &Value) -> Self {
        if connection["role"] == "DESTINATION" {
            Self::Outgoing
        } else {
            Self::Incoming
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Incoming => "INCOMING",
            Self::Outgoing => "OUTGOING",
            Self::Copy => "COPY",
        }
    }
}

pub fn metadata_snapshot(
    ctx: &mut impl Context,
    identity: &str,
    fields: &Value,
    version: Option<&str>,
) -> Result<Value> {
    let mut hashes = json!({});
    for field in FIELDS {
        let f = field.name();
        let cell = &fields[f];
        match cell["available"].as_bool() {
            Some(false) => continue,
            Some(true) if cell.get("value").is_some() => {
                hashes[f] = json!(field_hash(field, &cell["value"]))
            }
            _ => {
                return Err(Error::new(
                    "unavailable_value",
                    "This field is unavailable in the installed adapter.",
                ));
            }
        }
    }
    let mut snapshot = json!({"id":ctx.create_id(),"endpointIdentity":identity,"fields":fields,
        "observedAt":ctx.now(),"hashes":hashes});
    if let Some(v) = version {
        snapshot["remoteVersion"] = json!(v);
    }
    Ok(snapshot)
}

struct Comparison<'a> {
    native: Value,
    connection: &'a Value,
    snapshot: &'a Value,
    capabilities: &'a Value,
    direction: Direction,
}

impl Comparison<'_> {
    fn blocker(&self, f: &str, desired: &Value, previous_hash: &str) -> Option<&'static str> {
        let connection = self.connection;
        let outgoing = self.direction == Direction::Outgoing;
        let baseline = &connection["baseline"][f];
        if !baseline.is_null() && self.direction != Direction::Copy {
            if outgoing && baseline["hash"] != self.snapshot["hashes"][f] {
                return Some("The destination was edited directly. Review this conflict.");
            }
            if !outgoing && baseline["hash"] != previous_hash {
                return Some(
                    "Native metadata changed since the accepted source baseline. Review this conflict.",
                );
            }
        }
        if baseline.is_null()
            && connection["activated"] == true
            && connection["policy"] == "AUTOMATIC"
        {
            return Some(
                "An initial baseline is unavailable for this field. Review its first change explicitly.",
            );
        }
        let support = &self.capabilities["fields"][f];
        if support["readable"] != true || outgoing && support["writable"] != true {
            return Some("This field is unavailable in the installed adapter.");
        }
        if outgoing && (desired.is_null() || desired == "") && support["clearable"] != true {
            return Some("This destination cannot clear this field.");
        }
        None
    }

    fn change(&self, field: Field) -> Result<Option<Value>> {
        let f = field.name();
        let cell = &self.snapshot["fields"][f];
        if cell["available"] != true {
            return Ok(None);
        }
        let observed = &self.snapshot["hashes"][f];
        if !observed.is_string() || cell.get("value").is_none() {
            return Err(stale());
        }
        let connection = self.connection;
        let endpoint = &connection["endpoint"];
        let (previous, next) = if self.direction == Direction::Outgoing {
            (
                &cell["value"],
                connection["overrides"].get(f).unwrap_or(&self.native[f]),
            )
        } else {
            (&self.native[f], &cell["value"])
        };
        let desired = project_value(field, next, endpoint);
        let previous_hash = field_hash(field, &project_value(field, previous, endpoint));
        let desired_hash = field_hash(field, &desired);
        if previous_hash == desired_hash
            || connection["rejected"][f] == metadata_hash(&json!([observed, desired_hash]))
        {
            return Ok(None);
        }
        let mut change =
            json!({"field":f,"previous":previous,"proposed":desired,"observedHash":observed});
        if let Some(reason) = self.blocker(f, &desired, &previous_hash) {
            change["blocked"] = json!(reason);
        }
        Ok(Some(change))
    }
}

/// Propose only selected, observed values. Never infer a deletion from an
/// unavailable cell, and never perform a write during comparison.
pub fn plan_metadata(
    ctx: &mut impl Context,
    collection: &Value,
    connection: &Value,
    snapshot: &Value,
    capabilities: &Value,
    actor: &str,
    direction: Direction,
) -> Result<Value> {
    if connection["lifecycle"] != "ACTIVE" {
        return Err(Error::new(
            "route_paused",
            "Resume this route and refresh its comparison before applying changes.",
        ));
    }
    if !snapshot["endpointIdentity"].is_string()
        || snapshot["endpointIdentity"] != connection["endpoint"]["identity"]
    {
        return Err(stale());
    }
    let cmp = Comparison {
        native: native_metadata(collection),
        connection,
        snapshot,
        capabilities,
        direction,
    };
    let mut changes = vec![];
    // A reviewed switch to RELATED releases the writer without pulling
    // any values. A copy still requires a non-empty explicit selection.
    let fields = if connection["role"] == "RELATED"
        && direction != Direction::Copy
        && connection["fields"].as_array().is_some_and(Vec::is_empty)
    {
        Vec::new()
    } else {
        selected_fields(&connection["fields"])?
    };
    for field in fields {
        if let Some(change) = cmp.change(field)? {
            changes.push(change);
        }
    }
    let id = ctx.create_id();
    let state = if changes.iter().any(|c| c.get("blocked").is_some()) {
        "BLOCKED"
    } else {
        "PENDING"
    };
    // JSON.stringify emits null for an absent element of the command key
    // array, while nativeRevision in the response defaults to zero.
    let native_revision = collection["metadataRevision"].as_u64().unwrap_or(0);
    let key = metadata_hash(&json!([
        connection["id"],
        connection["revision"],
        collection["metadataRevision"],
        changes
    ]));
    Ok(
        json!({"id":id,"connectionId":connection["id"],"direction":direction.name(),
        "configurationRevision":connection["revision"],"nativeRevision":native_revision,
        "nativeHash":metadata_hash(&cmp.native),"remoteSnapshotId":snapshot["id"],
        "capabilityRevision":capabilities["revision"],"changes":changes,"state":state,
        "actorId":actor,"createdAt":ctx.now(),"attempts":0,"idempotencyKey":key,"outcomes":{}}),
    )
}
