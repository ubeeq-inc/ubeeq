//! Compare normalized editable fields without contacting a provider.
//!
//! Supply only the reviewed, user-visible fields. Differences include their
//! values and are not a filter for credentials or other private state.

mod canonical;
pub mod ghost;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub type Snapshot = Map<String, Value>;
pub use canonical::stable_json;

/// Missing fields and explicit JSON nulls are distinct. Keep the original
/// array order in the report, even though comparison ignores permutations.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldDiff {
    pub field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_synced: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<Value>,
    pub local_changed: bool,
    pub remote_changed: bool,
    pub conflict: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    InSync,
    LocalNewer,
    RemoteNewer,
    NonConflictingChanges,
    Conflict,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Report {
    pub status: Status,
    pub fields: Vec<FieldDiff>,
}

pub fn compare(baseline: &Snapshot, local: &Snapshot, remote: &Snapshot) -> Report {
    let mut keys: Vec<_> = baseline
        .keys()
        .chain(local.keys())
        .chain(remote.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut fields = Vec::new();
    for key in keys {
        let before = baseline.get(key);
        let left = local.get(key);
        let right = remote.get(key);
        let old = before.map(canonical::value);
        let new_local = left.map(canonical::value);
        let new_remote = right.map(canonical::value);
        let local_changed = old != new_local;
        let remote_changed = old != new_remote;
        if local_changed || remote_changed {
            fields.push(FieldDiff {
                field: key.clone(),
                last_synced: before.cloned(),
                local: left.cloned(),
                remote: right.cloned(),
                local_changed,
                remote_changed,
                conflict: local_changed && remote_changed && new_local != new_remote,
            });
        }
    }
    let status = if fields.iter().any(|d| d.conflict) {
        Status::Conflict
    } else {
        match (
            fields.iter().any(|d| d.local_changed),
            fields.iter().any(|d| d.remote_changed),
        ) {
            (false, false) => Status::InSync,
            (true, false) => Status::LocalNewer,
            (false, true) => Status::RemoteNewer,
            (true, true) => Status::NonConflictingChanges,
        }
    };
    Report { status, fields }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub baseline: Snapshot,
    pub remote: Snapshot,
    #[serde(flatten)]
    pub report: Report,
    pub updated_at: String,
}

/// The first observation uses the remote snapshot as its baseline. Keep a
/// divergent baseline until an adapter explicitly resolves the difference.
pub fn observe(
    baseline: Option<&Snapshot>,
    local: &Snapshot,
    remote: &Snapshot,
    updated_at: &str,
) -> Observation {
    let previous = baseline.unwrap_or(remote);
    let report = compare(previous, local, remote);
    Observation {
        baseline: if report.status == Status::InSync {
            remote
        } else {
            previous
        }
        .clone(),
        remote: remote.clone(),
        report,
        updated_at: updated_at.into(),
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    AcceptRemote,
    KeepLocal,
    CreateDetachedCopy,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct Resolution {
    pub action: Action,
    pub confirmed: bool,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Resolved {
    pub local: Snapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detached_copy: Option<Snapshot>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConfirmationRequired;

/// Choose editable fields only. The caller must check current authority and
/// versions, supply any adapter-specific exclusions, and assign fresh IDs.
pub fn resolve(
    local: &Snapshot,
    remote: &Snapshot,
    resolution: Resolution,
    excluded: &[&str],
) -> Result<Resolved, ConfirmationRequired> {
    if !resolution.confirmed {
        return Err(ConfirmationRequired);
    }
    let selected = if resolution.action == Action::AcceptRemote {
        remote
    } else {
        local
    };
    let detached_copy = (resolution.action == Action::CreateDetachedCopy).then(|| {
        remote
            .iter()
            .filter(|(key, _)| !excluded.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    });
    Ok(Resolved {
        local: selected.clone(),
        detached_copy,
    })
}
