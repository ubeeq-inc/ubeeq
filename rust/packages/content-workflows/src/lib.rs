//! Private authoring and draft commands for schema 1. Hosts bind a trusted partition and
//! check current access before releasing the result. None of these operations
//! resolves media, restores data, or grants publication authority.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
pub mod commands;
mod intake;
pub use commands::objects::content_asset_references;
mod portable;
mod projection;
use projection::{draft, preset, summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    NotFound,
    InvalidRecord,
}

type Result<T> = std::result::Result<T, ReadError>;

/// Single authorized Creator in one tenant. A preset has no embedded tenant.
/// Its partition must have been checked independently by the storage adapter.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    tenant: &'a str,
    creator: &'a str,
}

impl<'a> Scope<'a> {
    pub fn new(tenant: &'a str, creator: &'a str) -> Result<Self> {
        if tenant.trim().is_empty() || creator.trim().is_empty() {
            return Err(ReadError::InvalidRecord);
        }
        Ok(Self { tenant, creator })
    }

    fn owns_draft(self, row: &Value) -> bool {
        row["creatorId"] == self.creator && row["tenantId"] == self.tenant
    }

    fn owns_preset(self, row: &Value) -> bool {
        row["creatorId"] == self.creator && row.get("tenantId").is_none_or(|id| id == self.tenant)
    }

    /// Keep input order for equal canonical UTC timestamps.
    pub fn workflows(self, rows: &[Value]) -> Result<Value> {
        let mut items: Vec<_> = rows
            .iter()
            .filter(|r| self.owns_draft(r) && r["state"] != "cancelled")
            .map(summary)
            .collect::<Result<_>>()?;
        items.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
        Ok(json!({"items":items}))
    }

    /// A cancelled preparation can still be opened by ID, unlike a list or export.
    pub fn workflow(self, id: &str, row: &Value) -> Result<Value> {
        if !self.owns_draft(row) || row["id"] != id || id.is_empty() {
            return Err(ReadError::NotFound);
        }
        let d = draft(row)?;
        let (inference, pairs) = intake::suggest(&d["entry"], &d["objects"])?;
        Ok(json!({"draft":d,"inference":inference,"pairSuggestions":pairs}))
    }

    /// Read current presets in store order, or one preset's version history
    /// in descending numeric revision order. Archived versions are retained.
    pub fn presets(self, rows: &[Value], history_for: Option<&str>) -> Result<Value> {
        let mut items = Vec::new();
        for row in rows {
            if !self.owns_preset(row) {
                return Err(ReadError::InvalidRecord);
            }
            if history_for.is_none_or(|id| row["id"] == id) {
                items.push(preset(row)?);
            }
        }
        if history_for.is_some() {
            items.sort_by_key(|p| std::cmp::Reverse(p["revision"].as_u64()));
        }
        Ok(json!({"items":items}))
    }

    /// An archive can be restored into a different cell. Reject a mixed
    /// partition as a whole, including foreign cancelled drafts. Pass the full
    /// preset history in storage order, including old and archived versions.
    pub fn export(self, drafts: &[Value], preset_versions: &[Value]) -> Result<Value> {
        if !drafts.iter().all(|d| self.owns_draft(d))
            || !preset_versions.iter().all(|p| self.owns_preset(p))
        {
            return Err(ReadError::InvalidRecord);
        }
        portable::export(drafts, preset_versions)
    }
}
