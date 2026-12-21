//! Start a new preparation, optionally from an existing subject. Only
//! the authenticated host can provide actor, defaults and source snapshots.
use super::*;
mod target;
pub use target::{Collection, Subject, Work};

#[derive(Debug)]
pub struct Begin<'a> {
    actor: &'a str,
    operation: &'a str,
    entry: &'a Value,
    digest: String,
}

/// All inputs come from the same authorized cell, tenant and Creator.
/// For a target, supply a complete guarded catalogue of completed drafts.
/// A new draft ID is generated only by the host.
pub struct Start<'a> {
    pub draft_id: &'a str,
    pub now: &'a str,
    pub default_settings: &'a Value,
    pub previous: &'a [Value],
    pub creator_initial: Option<&'a str>,
    pub subject: Option<Subject<'a>>,
}

fn invalid_entry() -> Error {
    invalid("Choose a valid content entry context.")
}
fn collection_creation() -> Error {
    Error {
        status: 403,
        code: "access_denied",
        message: "Collection creation requires a Manager or administrator.",
    }
}

impl<'a> Begin<'a> {
    pub fn parse(actor: &'a str, body: &'a Value) -> Result<Self> {
        if actor.trim().is_empty() {
            return Err(Error {
                status: 401,
                code: "authentication_required",
                message: "An authenticated creator session is required.",
            });
        }
        let entry = &body["entry"];
        let intent = entry["intent"].as_str().ok_or_else(invalid_entry)?;
        if !matches!(
            intent,
            "new" | "work" | "collection" | "add" | "preview" | "announce"
        ) || entry.get("returnPath").is_some_and(|v| {
            v.as_str().is_none_or(|s| {
                !s.starts_with("/studio/") || s.contains('\\') || s.encode_utf16().count() > 2000
            })
        }) || entry
            .as_object()
            .ok_or_else(invalid_entry)?
            .keys()
            .any(|k| !matches!(k.as_str(), "intent" | "target" | "returnPath"))
        {
            return Err(invalid_entry());
        }
        if matches!(intent, "add" | "preview" | "announce") && entry["target"].is_null() {
            return Err(invalid("Choose the content to prepare."));
        }
        let operation = body["operationId"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(|| invalid("Use a stable operation identity."))?;
        let digest = fingerprint(&json!({"action":"begin","actorId":actor,"entry":entry}));
        Ok(Self {
            actor,
            operation,
            entry,
            digest,
        })
    }
    pub fn operation_id(&self) -> &str {
        self.operation
    }

    /// Determine what to resolve before issuing storage reads. A collection
    /// request always requires current management authority, even on replay.
    pub fn target(&self, can_manage: bool) -> Result<Option<Unit>> {
        if self.entry["intent"] == "collection" && !can_manage {
            return Err(collection_creation());
        }
        let Some(target) = self.entry.get("target") else {
            return Ok(None);
        };
        if target["revision"]
            .as_f64()
            .is_none_or(|n| n.fract() != 0.0 || !(0.0..=MAX_REVISION as f64).contains(&n))
            || target.as_object().is_none_or(|m| {
                m.keys()
                    .any(|k| !matches!(k.as_str(), "id" | "kind" | "revision"))
            })
        {
            return Err(invalid("Choose a valid content target."));
        }
        references::target(target, can_manage).map(Some)
    }

    fn prior(&self, scope: Scope<'_>, previous: &'a [Value]) -> Result<Option<&'a Value>> {
        let target = &self.entry["target"];
        let mut latest = None;
        let mut time = "";
        for row in previous {
            if !scope.owns_draft(row) {
                return Err(damaged());
            }
            if row["state"] != "completed" {
                continue;
            }
            if !row["units"]
                .as_array()
                .ok_or_else(damaged)?
                .iter()
                .any(|u| u["id"] == target["id"] && u["kind"] == target["kind"])
            {
                continue;
            }
            let timestamp = row["updatedAt"]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(damaged)?;
            // Keep the first occurrence on ties, as in the stable list sort.
            if timestamp > time {
                latest = Some(row);
                time = timestamp;
            }
        }
        Ok(latest)
    }

    fn replay(&self, scope: Scope<'_>, receipt: &Value) -> Result<Plan> {
        if receipt["digest"] != self.digest {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        let row = &receipt["result"];
        if !scope.owns_draft(row)
            || row["actorId"] != self.actor
            || row["revision"] != 1
            || row["state"] != "draft"
            || row["id"].as_str().is_none_or(|id| !valid_id(id))
            || row["operationIds"] != json!([self.operation])
            || fingerprint(&row["entry"]) != fingerprint(self.entry)
            || row["createdAt"] != row["updatedAt"]
            || !receipt["createdAt"].is_string()
        {
            return Err(damaged());
        }
        let response = draft(row)?;
        if response != *row
            || row["schemaVersion"] != 1
            || !row["createdAt"].is_string()
            || row["objects"] != json!([])
            || row["title"].as_str().is_none()
        {
            return Err(damaged());
        }
        validation::validate(row).map_err(|_| damaged())?;
        if let Some(target) = row["entry"].get("target") {
            if row["units"][0] != *target
                || row["changes"]["target"] != *target
                || row["changes"]["id"]
                    != format!("changes-{}", row["id"].as_str().ok_or_else(damaged)?)
            {
                return Err(damaged());
            }
        } else if row["units"] != json!([]) || row.get("changes").is_some() {
            return Err(damaged());
        }
        Ok(Plan {
            response,
            update: None,
        })
    }

    /// After authorization, check the existing operation receipt. A match
    /// needs no generated ID, previous draft, target or new writes. A fresh
    /// command must be committed with all read and permission conditions.
    pub fn plan(
        &self,
        scope: Scope<'_>,
        can_manage: bool,
        receipt: Option<&Value>,
        start: Option<Start<'a>>,
    ) -> Result<Plan> {
        let target = self.target(can_manage)?;
        if let Some(old) = receipt {
            return self.replay(scope, old);
        }
        let start = start.ok_or_else(damaged)?;
        let id = start.draft_id;
        if !valid_id(id)
            || !start.default_settings["announce"].is_object()
            || start.now.is_empty()
            || start.previous.iter().any(|d| d["id"] == id)
        {
            return Err(damaged());
        }
        let intent = self.entry["intent"].as_str().ok_or_else(invalid_entry)?;
        let explicit = matches!(intent, "work" | "collection");
        let mut row = json!({
            "id":id,"schemaVersion":1,"tenantId":scope.tenant,"creatorId":scope.creator,"actorId":self.actor,
            "revision":1,"createdAt":start.now,"updatedAt":start.now,"entry":self.entry,
            "checkpoint":if intent=="announce"{"announce"}else{"content"},"state":"draft","title":"",
            "arrangementConfirmed":target.is_some()||explicit,"collectionType":"collection","objects":[],"units":[],
            "settings":start.default_settings,"previews":[],"operationIds":[self.operation]
        });
        if explicit {
            row["arrangement"] = json!(intent)
        }
        if let Some(unit) = target {
            let subject = start.subject.ok_or_else(damaged)?;
            if let Some(old) = self.prior(scope, start.previous)? {
                let mut reusable = draft(old)?;
                if reusable["settings"] != old["settings"]
                    || reusable["previews"] != old["previews"]
                {
                    return Err(damaged());
                }
                if !reusable["settings"]["announce"].is_object() {
                    return Err(damaged());
                }
                reusable["settings"]
                    .as_object_mut()
                    .ok_or_else(damaged)?
                    .remove("releaseTime");
                row["settings"] = reusable["settings"].take();
                if !reusable["preset"].is_null() {
                    row["preset"] = reusable["preset"].take()
                }
                row["previews"] = reusable["previews"].take();
            }
            subject.hydrate(scope, &unit, &mut row, start.creator_initial)?;
        } else if start.subject.is_some() {
            return Err(damaged());
        }
        if intent == "preview" {
            row["settings"]["preview"] = json!("uploaded")
        }
        validation::validate(&row)?;
        if encoded_len(&row) > 180_000 {
            return Err(invalid(
                "This preparation is too large. Split it into smaller batches.",
            ));
        }
        let response = draft(&row)?;
        if response != row {
            return Err(damaged());
        }
        let receipt = json!({"result":row,"digest":self.digest,"createdAt":start.now});
        Ok(Plan {
            response,
            update: Some(Update {
                draft: row,
                receipt,
            }),
        })
    }
}
