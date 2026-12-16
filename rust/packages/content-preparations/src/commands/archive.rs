//! Portable working copies. A restore is a sequence of independently
//! replayable draft or preset-version inserts. No release is created.
use super::{
    Editor, Effect, Error, Record, Result, Setups, Transaction, Value, access, begin, conflict,
    error, fingerprint, http::Studio, identifier, invalid, json, list, manager, objects, presets,
    put, revision, scoped, target, text, validation, versions,
};
use std::collections::HashSet;

mod projection;
mod restore;
pub use restore::{Restore, Step};

fn bad() -> super::Failure {
    invalid("Choose a valid preparation archive.")
}

fn preset(view: &impl Setups, mut p: Value) -> Result<Value> {
    let creator = json!(text(&p["creatorId"])?);
    identifier(text(&p["id"])?)?;
    if revision(&p["revision"])? == 0 {
        return Err(bad());
    }
    validation::draft(&json!({"settings":p["settings"],"objects":[]}))?;
    projection::settings(&mut p["settings"])?;
    presets::normalize(view, &mut p)?;
    p["creatorId"] = creator;
    p["isDefault"] = json!(false);
    Ok(p)
}

/// Export a complete scoped snapshot, including versions which are no longer
/// current. An incomplete history or foreign row cannot be silently exported.
pub fn export(view: &impl Studio) -> Result<Value> {
    access(view, false)?;
    let scope = view.scope();
    let mut ids = HashSet::new();
    let mut drafts = vec![];
    for row in view.drafts()? {
        if !scoped(view, &row) || row.get("cellId").is_some_and(|v| v != scope.cell) {
            return Err(Error::AccessDenied.into());
        }
        if !ids.insert(row["id"].clone()) {
            return Err(conflict());
        }
        if row["state"] != "cancelled" {
            drafts.push(projection::draft(row, false)?);
        }
    }
    let mut history = vec![];
    let mut seen = HashSet::new();
    for row in view.preset_versions()? {
        presets::owned(view, &row)?;
        if !seen.insert((row["id"].clone(), row["revision"].clone())) {
            return Err(conflict());
        }
        history.push(preset(view, row)?);
    }
    for row in presets(view)? {
        if !seen.contains(&(row["id"].clone(), row["revision"].clone())) {
            return Err(conflict());
        }
    }
    Ok(
        json!({"schemaVersion":1,"destinationBindingsRequireReview":true,"drafts":drafts,"presets":history}),
    )
}

/// Validate and sanitize the *entire* archive before issuing the first
/// transaction. The source may be a different installation and Creator.
pub fn restore(view: &impl Setups, restore_id: &str, archive: &Value) -> Result<Restore> {
    access(view, false)?;
    identifier(restore_id).map_err(|_| invalid("Choose a stable preparation restore identity."))?;
    let drafts = list(&archive["drafts"]).map_err(|_| bad())?;
    let history = list(&archive["presets"]).map_err(|_| bad())?;
    if archive["schemaVersion"] != 1
        || archive["destinationBindingsRequireReview"] != true
        || drafts.len() > 1000
        || history.len() > 1000
    {
        return Err(bad());
    }
    let source = drafts.first().or_else(|| history.first());
    let mut seen = HashSet::new();
    let mut incoming = vec![];
    for row in drafts {
        if source
            .is_none_or(|s| s["creatorId"] != row["creatorId"] || s["tenantId"] != row["tenantId"])
            || !seen.insert(&row["id"])
        {
            return Err(bad());
        }
        let safe = projection::draft(row.clone(), true)?;
        if serde_json::to_vec(&safe).map_err(|_| bad())?.len() > 180000 {
            return Err(bad());
        }
        incoming.push(safe);
    }
    let mut previous = HashSet::new();
    let mut setups = vec![];
    for row in history {
        if source.is_none_or(|s| s["creatorId"] != row["creatorId"])
            || !previous.insert((&row["id"], &row["revision"]))
        {
            return Err(bad());
        }
        setups.push(preset(view, row.clone())?);
    }
    setups.sort_by_key(|p| p["revision"].as_u64());
    Restore::new(view, restore_id, incoming, setups)
}
