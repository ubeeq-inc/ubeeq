//! Collection metadata commands. Work on one private snapshot. A host
//! may supply a prefetched observation, but must guard its backing records
//! against edits when atomically committing the plan.
use super::*;
use std::collections::BTreeSet;

mod apply;
pub mod catalog;
mod commands;
pub mod import;
mod preview;
mod profile;
pub mod requests;
mod state;
pub mod view;
pub use commands::execute;
pub use profile::prepare_native_edit;
pub use state::{latest_snapshot, unavailable_capabilities};

/// Server-owned values. The client selects an identity from a scoped
/// catalogue and cannot supply an adapter, credentials or an observation.
pub struct Observation {
    pub snapshot: Value,
    pub capabilities: Value,
}
#[derive(Default)]
pub struct Legacy {
    pub endpoints: Vec<Value>,
    /// Stable destination identities of previously published collections.
    pub publication_identities: Vec<String>,
}

/// A single immutable permission and data snapshot for this command.
/// Bind the host to the authenticated session's tenant, Creator and home
/// cell and check all recorded authorizations again at commit. Errors
/// returned by the host must be safe to display without further redaction.
pub trait Host: Context {
    fn enabled(&self) -> bool;
    fn tenant(&self) -> &str;
    fn creator(&self) -> &str;
    fn cell(&self) -> &str;
    fn can_manage(&self, actor: &str) -> bool;
    fn legacy(&self, collection: &Value) -> Result<Legacy>;
    fn endpoints(&self, collection: &Value, actor: &str) -> Result<Vec<Value>>;
    fn read(
        &mut self,
        collection: &Value,
        state: &Value,
        actor: &str,
        endpoint: &Value,
    ) -> Result<Observation>;
    fn validate_destination(&self, collection: &Value, connection: &Value) -> Result<()>;
}

/// A commit proposal. No write, lease acquisition or dispatch occurs here.
/// A host must condition the entire plan on current permissions, revisions,
/// receipt identity and any directory or adapter dependencies it read.
pub struct Plan {
    pub state: Value,
    pub collection: Option<Value>,
    pub graph: Option<Value>,
    pub expected_graph_revision: Option<u64>,
    pub result_id: Option<String>,
    pub authorization_actors: BTreeSet<String>,
}

struct Editor<'a, H> {
    host: &'a mut H,
    before: &'a Value,
    state: Value,
    graph: Option<Value>,
    actors: BTreeSet<String>,
}

fn invalid_record() -> Error {
    Error::new(
        "stale_revision",
        "Metadata configuration changed. Refresh before retrying.",
    )
}
fn denied() -> Error {
    Error::new(
        "permission_denied",
        "Collection management permission is required.",
    )
}
fn string(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_record)
}
fn id(value: &Value) -> Result<&str> {
    string(&value["id"])
}
fn rows<'a>(state: &'a Value, key: &str) -> Result<&'a [Value]> {
    state[key]
        .as_array()
        .map(|r| r.as_slice())
        .ok_or_else(invalid_record)
}
fn list<'a>(state: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    state
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid_record)
}
fn clear(value: &mut Value, key: &str) {
    if let Some(map) = value.as_object_mut() {
        map.remove(key);
    }
}
fn is(value: &Value, one_of: &[&str]) -> bool {
    value.as_str().is_some_and(|s| one_of.contains(&s))
}
fn revision(c: &Value) -> u64 {
    c["metadataRevision"].as_u64().unwrap_or_default()
}
fn archived(c: &Value) -> bool {
    is(&c["status"], &["archived", "deleted"]) || c["managementState"] == "archived"
}
fn set_optional(value: &mut Value, key: &str, v: Option<&str>) {
    if let Some(x) = v {
        value[key] = json!(x);
    } else {
        clear(value, key);
    }
}

impl<'a, H: Host> Editor<'a, H> {
    fn start(
        host: &'a mut H,
        c: &Value,
        state: &Value,
        graph: &'a Value,
        actor: &str,
    ) -> Result<Self> {
        Self::open(host, c, state, graph, actor, false)
    }

    fn open(
        host: &'a mut H,
        c: &Value,
        state: &Value,
        graph: &'a Value,
        actor: &str,
        profile_edit: bool,
    ) -> Result<Self> {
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
            || actor.is_empty()
            || !host.can_manage(actor)
        {
            return Err(denied());
        }
        // A paused collection may still receive local profile changes.
        // Never use that path to reconnect a route or update a destination.
        if archived(c)
            && (!profile_edit
                || c["status"] == "deleted"
                || rows(state, "connections")?
                    .iter()
                    .any(|v| v["lifecycle"] == "ACTIVE" || v["activated"] == true))
        {
            return Err(Error::new(
                "route_paused",
                "Restore the collection before changing metadata relationships.",
            ));
        }
        string(&c["collectionId"])?;
        state::validate_state(state)?;
        Ok(Self {
            host,
            before: graph,
            state: state.clone(),
            graph: None,
            actors: BTreeSet::from([actor.to_owned()]),
        })
    }
    fn authorize(&mut self, actor: &str) -> Result<()> {
        if actor.is_empty() || !self.host.can_manage(actor) {
            return Err(denied());
        }
        self.actors.insert(actor.to_owned());
        Ok(())
    }
    fn finish(self, collection: Option<Value>, result_id: Option<String>) -> Result<Plan> {
        let expected_graph_revision = self
            .graph
            .as_ref()
            .map(|_| self.before["revision"].as_u64().ok_or_else(invalid_record))
            .transpose()?;
        Ok(Plan {
            state: self.state,
            collection,
            expected_graph_revision,
            graph: self.graph,
            result_id,
            authorization_actors: self.actors,
        })
    }
    fn reserve(&self, c: &Value, conn: &Value) -> Result<Value> {
        reserve_metadata_route(
            self.before,
            string(&c["collectionId"])?,
            conn,
            self.host.tenant(),
        )
    }
}
