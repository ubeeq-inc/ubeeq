//! DynamoDB row codec for the retained collection metadata schema.
//!
//! No AWS credentials, network client or unguarded commit path. Callers
//! own the table, consistent pagination, aggregate revision fence and
//! transaction-bound authorization. See the crate README.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use ubeeq_collection_metadata::{
    Error, Result, empty_graph, empty_state, service::Plan, validate_metadata_commit,
};

mod writes;
pub use writes::{Guard, Write, check_budget};

const GROUPS: [&str; 7] = [
    "connections",
    "snapshots",
    "proposals",
    "provenance",
    "audit",
    "executions",
    "commands",
];
pub const GRAPH_PK: &str = "COLLECTION_METADATA_GRAPH#INSTALLATION";
pub const GRAPH_SK: &str = "ROUTES";

fn invalid() -> Error {
    Error::new(
        "stale_revision",
        "Metadata changed. Refresh before retrying.",
    )
}
fn denied() -> Error {
    Error::new("permission_denied", "This collection is unavailable.")
}
fn budget(message: &'static str) -> Error {
    Error::new("storage_budget", message)
}
fn identifier(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}
fn number(v: &Value) -> Result<u64> {
    v.as_u64().ok_or_else(invalid)
}
fn validated_header(value: &Value) -> Result<()> {
    number(&value["revision"])?;
    if !value["initialized"].is_boolean()
        || !value["published"].is_object()
        || GROUPS.iter().any(|g| value.get(*g).is_some())
    {
        return Err(invalid());
    }
    Ok(())
}
fn sort_key(group: &str, v: &Value) -> Result<String> {
    let key = format!("{group}#{}", identifier(&v["id"])?);
    if key.len() > 1024 {
        return Err(budget("This metadata record exceeds its storage limit."));
    }
    Ok(key)
}

/// A collection partition in a table selected for one installation and
/// home cell. The scope comes from the verified host, never the body.
pub struct Partition<'a> {
    tenant: &'a str,
    creator: &'a str,
    cell: &'a str,
    id: &'a str,
    key: String,
}
impl<'a> Partition<'a> {
    pub fn new(
        tenant: &'a str,
        creator: &'a str,
        cell: &'a str,
        collection: &'a str,
    ) -> Result<Self> {
        let key = format!("TENANT#{tenant}#COLLECTION_METADATA#{collection}");
        if [tenant, creator, cell, collection].contains(&"")
            || tenant.contains("#COLLECTION_METADATA#")
            || key.len() > 2048
        {
            return Err(denied());
        }
        Ok(Self {
            tenant,
            creator,
            cell,
            id: collection,
            key,
        })
    }
    pub fn key(&self) -> &str {
        &self.key
    }
    fn scoped(&self, row: &Value) -> Result<()> {
        for (key, expected) in [
            ("tenantId", self.tenant),
            ("creatorId", self.creator),
            ("cellId", self.cell),
            ("collectionId", self.id),
        ] {
            if row.get(key).is_some_and(|v| v != expected) {
                return Err(denied());
            }
        }
        Ok(())
    }
    /// Load **all** pages of one strongly consistent partition query.
    /// Sort by DynamoDB's UTF-8 sort key order. Check header ownership
    /// before exposing any child value, including on an empty page.
    pub fn load(&self, rows: &[Value]) -> Result<Value> {
        if rows.is_empty() {
            return Ok(empty_state());
        }
        let mut ordered = BTreeMap::new();
        for row in rows {
            if row["PK"] != self.key {
                return Err(denied());
            }
            self.scoped(row)?;
            if ordered.insert(identifier(&row["SK"])?, row).is_some() {
                return Err(invalid());
            }
        }
        let head = ordered.remove("STATE").ok_or_else(invalid)?;
        if head["creatorId"] != self.creator {
            return Err(denied());
        }
        let header = &head["header"];
        self.scoped(header)?;
        validated_header(header)?;
        if number(&head["revision"])? == 0 || head["revision"] != header["revision"] {
            return Err(invalid());
        }
        let mut out = empty_state();
        out.as_object_mut()
            .ok_or_else(invalid)?
            .extend(header.as_object().ok_or_else(invalid)?.clone());
        for (sk, row) in ordered {
            let group = identifier(&row["group"])?;
            let value = &row["value"];
            if !GROUPS.contains(&group) || sk != sort_key(group, value)? {
                return Err(invalid());
            }
            self.scoped(value)?;
            out[group]
                .as_array_mut()
                .ok_or_else(invalid)?
                .push(value.clone())
        }
        Ok(out)
    }
}
/// The graph is installation-wide. It cannot be selected by a request
/// tenant and must never be returned as a Creator-facing view.
pub fn graph(row: Option<&Value>) -> Result<Value> {
    let Some(row) = row else {
        return Ok(empty_graph());
    };
    let graph = &row["graph"];
    if row["PK"] != GRAPH_PK
        || row["SK"] != GRAPH_SK
        || number(&row["revision"])? == 0
        || row["revision"] != graph["revision"]
        || !graph["routes"].is_array()
    {
        return Err(invalid());
    }
    Ok(graph.clone())
}
