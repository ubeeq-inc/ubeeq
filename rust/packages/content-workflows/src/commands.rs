//! Plan a single conditional draft edit from records already admitted by
//! the host. All inputs, including receipts, must come from the same
//! authorized cell and Creator. The response is safe to return only after
//! the host revalidates access and commits the entire plan atomically.
use crate::{ReadError, Scope, projection::draft};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use ubeeq_runtime_contracts::identity::{encoded_len, fingerprint};
mod apply;
mod validation;

type Result<T> = std::result::Result<T, Error>;
const MAX_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub code: &'static str,
    pub message: &'static str,
}
fn invalid(message: &'static str) -> Error {
    Error {
        status: 400,
        code: "invalid_input",
        message,
    }
}
fn conflict(message: &'static str) -> Error {
    Error {
        status: 409,
        code: "revision_conflict",
        message,
    }
}
fn missing() -> Error {
    Error {
        status: 404,
        code: "not_found",
        message: "Preparation not found.",
    }
}
fn damaged() -> Error {
    Error {
        status: 503,
        code: "unsupported_operation",
        message: "Content preparation records are unavailable.",
    }
}
impl From<ReadError> for Error {
    fn from(_: ReadError) -> Self {
        damaged()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Cancel,
    ApplyPreset,
    ApplyReviewedPreset,
}

/// Capture the exact legacy command fields. A missing field and a supplied
/// null have different identities. The reviewed route shares the apply
/// identity but makes the selected version mandatory.
#[derive(Debug)]
pub struct Command<'a> {
    action: Action,
    id: &'a str,
    operation: &'a str,
    digest: String,
    expected: Option<u64>,
    preset: Option<&'a Value>,
    reviewed: Option<u64>,
}

/// A gallery containing only images is eligible for an image preset.
/// An empty gallery is still a gallery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkMedia {
    pub kind: String,
    pub gallery_components: Vec<String>,
}

/// Missing Works must be confirmed explicitly with a None entry in
/// work_media. Read failures must abort the edit.
#[derive(Default)]
pub struct State<'a> {
    pub receipt: Option<&'a Value>,
    pub draft: Option<&'a Value>,
    pub presets: &'a [Value],
    pub work_media: BTreeMap<String, Option<WorkMedia>>,
}

#[derive(Debug, PartialEq)]
pub struct Update {
    pub draft: Value,
    pub receipt: Value,
}
#[derive(Debug, PartialEq)]
pub struct Plan {
    /// Only this projection belongs in the response.
    pub response: Value,
    /// None identifies a replay. Never rewrite the current draft on replay.
    pub update: Option<Update>,
}

fn valid_id(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn revision(n: &Value) -> Option<u64> {
    n.as_f64()
        .filter(|v| v.fract() == 0.0 && (1.0..=MAX_REVISION as f64).contains(v))
        .map(|v| v as u64)
}

impl<'a> Command<'a> {
    pub fn parse(action: Action, id: &'a str, input: &'a Value) -> Result<Self> {
        let apply = action != Action::Cancel;
        let reviewed = if apply
            && (action == Action::ApplyReviewedPreset
                || input.get("expectedPresetRevision").is_some())
        {
            Some(
                revision(&input["expectedPresetRevision"])
                    .ok_or_else(|| invalid("Choose a valid reviewed preset version."))?,
            )
        } else {
            None
        };
        let operation = input["operationId"]
            .as_str()
            .filter(|op| valid_id(op))
            .ok_or_else(|| invalid("Use a stable operation identity."))?;
        if !valid_id(id) {
            return Err(missing());
        }
        let mut identity = json!({"id":id,"action":if apply{"apply-preset"}else{"cancel"}});
        let mut include = |key: &str| {
            if let Some(field) = input.get(key) {
                identity[key] = field.clone()
            }
        };
        include("expectedRevision");
        if apply {
            include("presetId");
            include("expectedPresetRevision");
        }
        Ok(Self {
            action,
            id,
            operation,
            digest: fingerprint(&identity),
            expected: revision(&input["expectedRevision"]),
            preset: input.get("presetId"),
            reviewed,
        })
    }
    pub fn operation_id(&self) -> &str {
        self.operation
    }
    pub fn workflow_id(&self) -> &str {
        self.id
    }

    fn replay(&self, scope: Scope<'_>, receipt: &Value) -> Result<Plan> {
        if receipt["digest"] != self.digest {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        let result = &receipt["result"];
        let correct_state = match self.action {
            Action::Cancel => result["state"] == "cancelled",
            _ => {
                result["state"] == "draft"
                    && result["preset"]["id"].is_string()
                    && self
                        .reviewed
                        .is_none_or(|rev| result["preset"]["revision"] == rev)
                    && self
                        .preset
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .is_none_or(|id| result["preset"]["id"] == id)
            }
        };
        if !correct_state
            || !scope.owns_draft(result)
            || result["id"] != self.id
            || result["revision"] != self.expected.ok_or_else(damaged)? + 1
            || result["operationIds"]
                .as_array()
                .and_then(|ids| ids.last())
                .is_none_or(|op| op != self.operation)
            || result.get("review").is_some()
            || !receipt["createdAt"].is_string()
        {
            return Err(damaged());
        }
        Ok(Plan {
            response: draft(result)?,
            update: None,
        })
    }

    /// The host supplies its UTC timestamp and a consistent snapshot.
    /// Conditional persistence must also guard the generation and every
    /// admission dependency. No state is changed by this method.
    pub fn plan(&self, scope: Scope<'_>, state: State<'_>, now: &str) -> Result<Plan> {
        if let Some(receipt) = state.receipt {
            return self.replay(scope, receipt);
        }
        let original = state
            .draft
            .filter(|row| scope.owns_draft(row) && row["id"] == self.id)
            .ok_or_else(missing)?;
        let rev = original["revision"]
            .as_u64()
            .filter(|rev| (1..MAX_REVISION).contains(rev))
            .ok_or_else(damaged)?;
        if self.expected != Some(rev) || original["state"] != "draft" {
            return Err(conflict(
                "This preparation changed. Reload its current draft before saving.",
            ));
        }
        if original["schemaVersion"] != 1 || now.is_empty() {
            return Err(damaged());
        }
        let mut row = original.clone();
        match self.action {
            Action::Cancel => row["state"] = json!("cancelled"),
            _ => self.apply(scope, &mut row, &state)?,
        }
        row["revision"] = json!(rev + 1);
        row["updatedAt"] = json!(now);
        row.as_object_mut().ok_or_else(damaged)?.remove("review");
        let ops = row["operationIds"].as_array_mut().ok_or_else(damaged)?;
        ops.drain(..ops.len().saturating_sub(99));
        ops.push(json!(self.operation));
        validation::validate(&row)?;
        if encoded_len(&row) > 180_000 {
            return Err(invalid(
                "This preparation is too large. Split it into smaller batches.",
            ));
        }
        let response = draft(&row)?;
        let receipt = json!({"digest":self.digest,"createdAt":now,"result":row});
        Ok(Plan {
            response,
            update: Some(Update {
                draft: row,
                receipt,
            }),
        })
    }
}
