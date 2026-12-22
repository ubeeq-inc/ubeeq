//! Capture or revise a reusable setup. The host authorizes the operation,
//! reads one Creator's current catalogue and checks the receipt first.
//! Store every affected version and current row, the receipt, catalogue
//! generation and audit evidence together. Never overwrite a past version.
use super::*;
use crate::projection::preset;
use std::collections::BTreeSet;

mod announcement;
mod setup;

pub(super) fn check_reusable(row: &Value) -> Result<()> {
    setup::reusable(row).map(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Capture,
    Revise,
}

pub struct PresetCommand<'a> {
    kind: Operation,
    id: &'a str,
    operation: &'a str,
    expected: Option<u64>,
    input: Option<&'a Value>,
    digest: String,
}

/// First saved Work's reusable setup when the draft has no explicit metadata.
/// The host must bind the source to the same cell and guard all its reads.
/// None in settings means that this Work was confirmed missing.
pub struct WorkSetup<'a> {
    pub tenant_id: &'a str,
    pub creator_id: &'a str,
    pub work_id: &'a str,
    pub settings: Option<&'a Value>,
}

/// Only the host may choose the new ID or resolve Work settings.
pub struct Capture<'a> {
    pub preset_id: &'a str,
    pub setup: Option<WorkSetup<'a>>,
}

#[derive(Debug, PartialEq)]
pub struct PresetUpdate {
    /// Prior defaults first, then the requested preset. Insert each as a
    /// new historical version and replace its current pointer conditionally.
    pub versions: Vec<Value>,
    pub receipt: Value,
}
#[derive(Debug, PartialEq)]
pub struct PresetPlan {
    pub response: Value,
    /// None on a verified replay, even if current defaults have changed.
    pub update: Option<PresetUpdate>,
}

fn matches_default(a: &Value, b: &Value) -> bool {
    ["arrangement", "media", "previewOrigin", "collectionType"]
        .iter()
        .all(|key| a["applicability"][key] == b["applicability"][key])
}
fn increment(row: &Value) -> Result<u64> {
    row["revision"]
        .as_u64()
        .filter(|n| (1..MAX_REVISION).contains(n))
        .map(|n| n + 1)
        .ok_or_else(damaged)
}
fn stale() -> Error {
    conflict("This preparation changed. Reload its current draft before saving.")
}
fn invalid_changes() -> Error {
    invalid("Choose valid preset changes.")
}
fn ready_error(kind: Operation) -> Error {
    Error {
        status: 409,
        code: "preset_incompatible",
        message: match kind {
            Operation::Capture => "Save a ready content unit before capturing its setup.",
            Operation::Revise => "Choose a saved matching content unit before updating the preset.",
        },
    }
}

impl<'a> PresetCommand<'a> {
    pub fn parse(kind: Operation, id: &'a str, body: &'a Value) -> Result<Self> {
        let operation = body["operationId"]
            .as_str()
            .filter(|v| valid_id(v))
            .ok_or_else(|| invalid("Use a stable operation identity."))?;
        if !valid_id(id) {
            return Err(match kind {
                Operation::Capture => missing(),
                Operation::Revise => stale(),
            });
        }
        let (action, source) = match kind {
            Operation::Capture => ("preset", "preset"),
            Operation::Revise => ("revise-preset", "patch"),
        };
        let mut identity = json!({"action":action,"id":id});
        if let Some(v) = body.get("expectedRevision") {
            identity["expectedRevision"] = v.clone()
        }
        let input = body.get(source);
        if let Some(v) = input {
            identity["input"] = v.clone()
        }
        Ok(Self {
            kind,
            id,
            operation,
            expected: revision(&body["expectedRevision"]),
            input,
            digest: fingerprint(&identity),
        })
    }

    pub fn operation_id(&self) -> &str {
        self.operation
    }
    /// Optional draft dependency. Never address a physical key with an
    /// unvalidated client field. Omit all dependency reads on replay.
    pub fn workflow_id(&self) -> Option<&str> {
        match self.kind {
            Operation::Capture => Some(self.id),
            Operation::Revise => self.input.and_then(|p| p["workflowId"].as_str()),
        }
        .filter(|id| valid_id(id))
    }

    fn replay(&self, scope: Scope<'_>, receipt: &Value) -> Result<PresetPlan> {
        if receipt["digest"] != self.digest {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        let row = &receipt["result"];
        if !scope.owns_preset(row)
            || !receipt["createdAt"].is_string()
            || row["id"].as_str().is_none_or(|s| !valid_id(s))
            || match self.kind {
                Operation::Capture => row["revision"] != 1,
                Operation::Revise => {
                    row["id"] != self.id
                        || row["revision"] != self.expected.ok_or_else(damaged)? + 1
                }
            }
        {
            return Err(damaged());
        }
        let response = preset(row)?;
        if response["settings"] != row["settings"]
            || setup::reusable(&response).map_err(|_| damaged())? != response
        {
            return Err(damaged());
        }
        Ok(PresetPlan {
            response,
            update: None,
        })
    }

    fn draft<'s>(
        &self,
        scope: Scope<'_>,
        state: &State<'s>,
        revision: Option<u64>,
    ) -> Result<&'s Value> {
        let id = self.workflow_id().ok_or_else(missing)?;
        let row = state
            .draft
            .filter(|r| scope.owns_draft(r) && r["id"] == id)
            .ok_or_else(missing)?;
        if row["schemaVersion"] != 1 {
            return Err(damaged());
        }
        if revision.is_none() || revision != row["revision"].as_u64() || !setup::ready(row)? {
            return Err(ready_error(self.kind));
        }
        Ok(row)
    }

    fn revise(&self, scope: Scope<'_>, state: &State<'_>) -> Result<Value> {
        let old = state
            .presets
            .iter()
            .find(|row| row["id"] == self.id)
            .ok_or_else(stale)?;
        if self.expected != old["revision"].as_u64() {
            return Err(stale());
        }
        let patch = self
            .input
            .filter(|p| p.is_object())
            .ok_or_else(invalid_changes)?;
        if patch
            .as_object()
            .ok_or_else(invalid_changes)?
            .keys()
            .any(|key| {
                !matches!(
                    key.as_str(),
                    "name" | "archived" | "isDefault" | "workflowId" | "workflowRevision"
                )
            })
            || ["archived", "isDefault"]
                .iter()
                .any(|k| patch.get(k).is_some_and(|v| !v.is_boolean()))
        {
            return Err(invalid_changes());
        }
        let mut next = preset(old)?;
        if !patch["workflowId"].is_null()
            && patch["workflowId"] != ""
            && patch["workflowId"] != false
            && patch["workflowId"] != 0
        {
            let row = self.draft(scope, state, revision(&patch["workflowRevision"]))?;
            if row["arrangement"] != old["applicability"]["arrangement"] {
                return Err(ready_error(self.kind));
            }
            next["settings"] = row["settings"].clone();
        }
        for key in ["name", "isDefault", "archived"] {
            if !patch[key].is_null() {
                next[key] = patch[key].clone()
            }
        }
        if next["archived"] == true {
            next["isDefault"] = json!(false)
        }
        next["revision"] = increment(old)?.into();
        setup::reusable(&next)
    }

    fn capture(
        &self,
        scope: Scope<'_>,
        state: &State<'_>,
        capture: Option<Capture<'_>>,
    ) -> Result<Value> {
        let row = self.draft(scope, state, self.expected)?;
        let seed = capture.ok_or_else(damaged)?;
        if !valid_id(seed.preset_id) || state.presets.iter().any(|p| p["id"] == seed.preset_id) {
            return Err(damaged());
        }
        let mut settings = row["settings"].clone();
        if settings["metadata"].is_null()
            && let Some(work) = row["units"]
                .as_array()
                .ok_or_else(damaged)?
                .iter()
                .find(|r| r["kind"] == "work")
        {
            let source = seed.setup.ok_or_else(damaged)?;
            if source.creator_id != scope.creator
                || source.tenant_id != scope.tenant
                || work["id"] != source.work_id
                || state
                    .work_media
                    .get(source.work_id)
                    .is_some_and(|v| v.is_some() != source.settings.is_some())
            {
                return Err(damaged());
            }
            if let Some(setup) = source.settings {
                settings["metadata"] = setup::metadata(setup)?
            }
        }
        let mut applicability =
            json!({"arrangement":row["arrangement"],"media":apply::media(row,state)?});
        if row["arrangement"] == "collection" {
            let ty = &settings["structure"]["collectionType"];
            if let Some(choice) = if ty.is_null() {
                row.get("collectionType")
            } else {
                Some(ty)
            } {
                applicability["collectionType"] = choice.clone()
            }
        }
        let input = self.input.unwrap_or(&Value::Null);
        setup::reusable(&json!({
            "id":seed.preset_id,"creatorId":scope.creator,"schemaVersion":1,"revision":1,
            "name":input["name"],"isDefault":input["isDefault"]==true,"archived":false,
            "applicability":applicability,"settings":settings
        }))
    }

    /// Supply a fresh capture identity only for a new capture. The expected
    /// revision refers to the draft for capture and to the preset for revision.
    pub fn plan(
        &self,
        scope: Scope<'_>,
        state: State<'_>,
        now: &str,
        capture: Option<Capture<'_>>,
    ) -> Result<PresetPlan> {
        if let Some(receipt) = state.receipt {
            return self.replay(scope, receipt);
        }
        let mut seen = BTreeSet::new();
        for row in state.presets {
            let id = row["id"]
                .as_str()
                .filter(|v| valid_id(v))
                .ok_or_else(damaged)?;
            if !scope.owns_preset(row)
                || !seen.insert(id)
                || preset(row)?["settings"] != row["settings"]
            {
                return Err(damaged());
            }
        }
        if now.is_empty() {
            return Err(damaged());
        }
        let response = match self.kind {
            Operation::Revise => self.revise(scope, &state)?,
            Operation::Capture => self.capture(scope, &state, capture)?,
        };
        let mut versions = Vec::new();
        if response["isDefault"] == true {
            for other in state.presets {
                if other["id"] != response["id"]
                    && other["isDefault"] == true
                    && matches_default(other, &response)
                {
                    let mut version = preset(other)?;
                    if setup::reusable(&version)? != version {
                        return Err(damaged());
                    }
                    version["isDefault"] = json!(false);
                    version["revision"] = increment(other)?.into();
                    versions.push(version)
                }
            }
        }
        versions.push(response.clone());
        let receipt = json!({"result":response,"digest":self.digest,"createdAt":now});
        Ok(PresetPlan {
            response,
            update: Some(PresetUpdate { versions, receipt }),
        })
    }
}
