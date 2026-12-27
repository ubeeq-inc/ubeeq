//! Compare authorized JSON snapshots without changing either side. Adapters
//! own provider-specific normalization, access, version checks and writes.
use serde_json::{Value, json};
use std::collections::BTreeSet;
pub mod discord;
mod stable;
pub use stable::stable_json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSnapshot,
    ConfirmationRequired,
    UnsupportedAction,
    InvalidLocale,
}
impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidSnapshot => "A complete JSON object snapshot is required.",
            Self::ConfirmationRequired => "Explicit reconciliation confirmation is required.",
            Self::UnsupportedAction => "Unsupported reconciliation action.",
            Self::InvalidLocale => "Snapshot ordering is unavailable.",
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
type Map = serde_json::Map<String, Value>;
fn fields(record: &Value) -> Result<&Map> {
    record.as_object().ok_or(Error::InvalidSnapshot)
}

/// Missing keys are distinct from explicit null. Array order is ignored
/// under the integration snapshot contract, including nested arrays.
pub fn equivalent(a: Option<&Value>, b: Option<&Value>) -> Result<bool> {
    match (a, b) {
        (None, None) => Ok(true),
        (Some(a), Some(b)) => Ok(stable_json(a)? == stable_json(b)?),
        _ => Ok(false),
    }
}

/// Preserve the supplied values in the diagnostic row. Ordering and
/// normalization affect only equality, never the recorded evidence.
pub fn diff(previous: &Value, local: &Value, remote: &Value) -> Result<Vec<Value>> {
    let maps = [fields(previous)?, fields(local)?, fields(remote)?];
    let fields = maps
        .iter()
        .flat_map(|map| map.keys())
        .collect::<BTreeSet<_>>();
    let mut fields = fields.into_iter().collect::<Vec<_>>();
    fields.sort_by(|x, y| x.encode_utf16().cmp(y.encode_utf16()));
    let mut changed = vec![];
    for field in fields {
        let [before, ours, theirs] = maps.map(|m| m.get(field));
        let local_changed = !equivalent(before, ours)?;
        let remote_changed = !equivalent(before, theirs)?;
        if !local_changed && !remote_changed {
            continue;
        }
        let conflict = local_changed && remote_changed && !equivalent(ours, theirs)?;
        let mut record = json!({"field":field});
        for (name, value) in [("lastSynced", before), ("local", ours), ("remote", theirs)] {
            if let Some(value) = value {
                record[name] = value.clone()
            }
        }
        record["localChanged"] = json!(local_changed);
        record["remoteChanged"] = json!(remote_changed);
        record["conflict"] = json!(conflict);
        changed.push(record);
    }
    Ok(changed)
}

pub fn status(diffs: &[Value]) -> Result<&'static str> {
    let (mut local, mut remote, mut conflict) = (false, false, false);
    for field in diffs {
        local |= field["localChanged"]
            .as_bool()
            .ok_or(Error::InvalidSnapshot)?;
        remote |= field["remoteChanged"]
            .as_bool()
            .ok_or(Error::InvalidSnapshot)?;
        conflict |= field["conflict"].as_bool().ok_or(Error::InvalidSnapshot)?;
    }
    Ok(match (conflict, local, remote) {
        (true, _, _) => "conflict",
        (false, true, true) => "non_conflicting_changes",
        (false, true, false) => "local_newer",
        (false, false, true) => "remote_newer",
        (false, false, false) => "in_sync",
    })
}

/// First observations use the remote snapshot as baseline. Never advance
/// an existing baseline during a divergent observation.
pub fn observe(baseline: Option<&Value>, local: &Value, remote: &Value, at: &str) -> Result<Value> {
    let previous = baseline.unwrap_or(remote);
    let changes = diff(previous, local, remote)?;
    let state = status(&changes)?;
    let next = if state == "in_sync" { remote } else { previous };
    Ok(json!({"baseline":next,"remote":remote,"status":state,"fields":changes,"updatedAt":at}))
}

/// Return a local proposal only. An adapter must bind confirmation to
/// the exact observations and apply the proposal under their revisions.
pub fn resolve(
    local: &Value,
    remote: &Value,
    action: &str,
    confirmed: bool,
    exclude: &[&str],
) -> Result<Value> {
    if !confirmed {
        return Err(Error::ConfirmationRequired);
    }
    fields(local)?;
    fields(remote)?;
    match action {
        "accept_remote" => Ok(json!({"local":remote})),
        "keep_local" => Ok(json!({"local":local})),
        "create_detached_copy" => {
            let mut copy = remote.clone();
            let items = copy.as_object_mut().ok_or(Error::InvalidSnapshot)?;
            for key in exclude {
                items.remove(*key);
            }
            Ok(json!({"local":local,"detachedCopy":copy}))
        }
        _ => Err(Error::UnsupportedAction),
    }
}
