//! First-delivery announcement plans. These are pure proposals, with no
//! authority to send. A host supplies trusted observations and commits a
//! transition alongside its preconditions, audit and durable work.
use super::{identity, instant};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::OffsetDateTime;
mod delivery;
pub mod history;
pub mod preferences;
pub use delivery::{aggregate, check_send, replace_unsent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanError {
    pub code: &'static str,
    pub message: &'static str,
}
impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for PlanError {}
type Result<T> = std::result::Result<T, PlanError>;
const fn fail(code: &'static str, message: &'static str) -> PlanError {
    PlanError { code, message }
}
const fn conflict(message: &'static str) -> PlanError {
    fail("GENERATION_CONFLICT", message)
}
const fn invalid(message: &'static str) -> PlanError {
    fail("INVALID_INPUT", message)
}
const BAD: PlanError = invalid("Choose a valid announcement plan.");
const STALE: PlanError =
    conflict("This announcement changed. Reload its current revision before applying changes.");
const MAX: u64 = 9_007_199_254_740_991;

fn id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .and_then(|s| identity(s).ok())
        .ok_or(invalid("A bounded, nonempty identity is required."))
}
fn present(value: &Value) -> bool {
    value.as_str().is_some_and(|v| !v.is_empty())
}
fn at(value: &Value) -> Result<OffsetDateTime> {
    let s = value.as_str().ok_or(BAD)?;
    if let Some(t) = instant(s) {
        return Ok(t);
    }
    // Date.parse normalizes a day up to 31 in a short month and midnight
    // written as 24:00. Core rejects these with a distinct civil-time error.
    if s.is_ascii()
        && let Some(civil) = s.get(..19)
    {
        let mut probe = s.to_owned();
        if civil
            .get(8..10)
            .is_some_and(|d| matches!(d, "29" | "30" | "31"))
        {
            probe.replace_range(8..10, "01");
        }
        if &civil[11..] == "24:00:00"
            && !s[19..].strip_prefix('.').is_some_and(|fraction| {
                fraction
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .any(|d| d != b'0')
            })
        {
            probe.replace_range(11..13, "00");
        }
        if probe != s && instant(&probe).is_some() {
            return Err(invalid("Choose a valid calendar date and clock time."));
        }
    }
    Err(invalid("An explicit UTC or offset timestamp is required."))
}
fn late_limit(policy: &Value) -> Result<Option<u64>> {
    let err = invalid(
        "Choose a late policy and a nonnegative maximum lateness, or explicitly remove the limit.",
    );
    if !matches!(policy["mode"].as_str(), Some("hold" | "send_when_ready")) {
        return Err(err);
    }
    match policy.get("maximumLatenessMs") {
        Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().filter(|n| *n <= MAX).map(Some).ok_or(err),
        None => Err(err),
    }
}
fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| (1..=MAX).contains(n))
}
fn next(value: &Value) -> Result<u64> {
    positive(value)
        .filter(|n| *n < MAX)
        .map(|n| n + 1)
        .ok_or(STALE)
}
/// Check the revision and, for destination edits and sends, the generation.
pub fn check_revision(plan: &Value, expected: u64, generation: Option<u64>) -> Result<()> {
    if positive(&plan["revision"]) != Some(expected)
        || generation.is_some_and(|g| positive(&plan["generation"]) != Some(g))
    {
        return Err(STALE);
    }
    Ok(())
}
/// Keep the first position of each distinct hold and the latest evidence
/// for that position. Missing fields in the original tuple serialize as null.
fn advance(plan: &Value, change: Value, now: &Value) -> Result<Value> {
    at(now)?;
    let mut row = plan.clone();
    row.as_object_mut()
        .ok_or(BAD)?
        .extend(change.as_object().ok_or(BAD)?.clone());
    row["revision"] = json!(next(&plan["revision"])?);
    row["updatedAt"] = now.clone();
    let mut indexes = HashMap::new();
    let mut holds = Vec::new();
    for h in row["holds"].as_array().ok_or(BAD)? {
        let identity = json!([
            h["code"],
            h["resultId"],
            h["destinationKey"],
            h["message"],
            h["requiresReview"]
        ])
        .to_string();
        let index = *indexes.entry(identity).or_insert(holds.len());
        if index == holds.len() {
            holds.push(h.clone());
        } else {
            holds[index] = h.clone();
        }
    }
    row["holds"] = Value::Array(holds);
    Ok(row)
}

/// Construct a plan from authorized fields. Imported history and pre-existing
/// authoring reservations cannot be used to initiate a new delivery.
pub fn create(input: &Value) -> Result<Value> {
    late_limit(&input["latePolicy"])?;
    for field in ["planId", "tenantId", "creatorId", "actorId"] {
        id(&input[field])?;
    }
    let now = &input["now"];
    at(now)?;
    let preferences = &input["effectivePreferences"];
    let automatic = input["origin"] == "collection_automation";
    let kind = input["kind"].as_str().unwrap_or_default();
    if !matches!(
        input["origin"].as_str(),
        Some("manual" | "collection_automation")
    ) || !matches!(input["behaviour"].as_str(), Some("draft" | "automatic"))
        || !matches!(kind, "initial" | "additions" | "follow_up" | "ad_hoc")
        || positive(&input["authorizationRevision"]).is_none()
        || automatic
            && (!present(&input["releaseId"])
                || !present(&input["collectionId"])
                || !preferences.is_object())
        || kind == "follow_up" && !present(&input["parentPlanId"])
        || ["materialization", "releaseReadyAt", "schedule"]
            .iter()
            .any(|key| input.get(key).is_some())
    {
        return Err(invalid(
            "An authorized plan requires valid origin, trigger, parent and preference provenance.",
        ));
    }
    if automatic
        && matches!(kind, "initial" | "additions")
        && preferences["settings"][kind]["behaviour"] != input["behaviour"]
    {
        return Err(invalid(
            "The plan behaviour must match its authorized preference snapshot.",
        ));
    }
    let gate = if kind == "follow_up" {
        "waiting_parent"
    } else if present(&input["releaseId"]) {
        "waiting_publication"
    } else {
        "ready_to_prepare"
    };
    let mut row = input.clone();
    let fields = row.as_object_mut().ok_or(BAD)?;
    fields.remove("now");
    fields.insert("schemaVersion".into(), json!(1));
    fields.insert("stage".into(), json!("first_delivery"));
    fields.insert("gateState".into(), json!(gate));
    fields.insert("holds".into(), json!([]));
    fields.insert("revision".into(), json!(1));
    fields.insert("generation".into(), json!(1));
    fields.insert("createdAt".into(), now.clone());
    fields.insert("updatedAt".into(), now.clone());
    Ok(row)
}
fn reviewed_holds(input: &Value, plan: &Value) -> Result<(Value, Vec<Value>)> {
    let mut auth = positive(&plan["authorizationRevision"]).ok_or(BAD)?;
    let reviewed = input.get("reviewedAuthorizationRevision");
    if let Some(v) = reviewed {
        auth = positive(v).filter(|n| *n > auth).ok_or(conflict(
            "Review must record a newer authorization revision.",
        ))?;
    }
    let mut holds = match input.get("validationHolds") {
        Some(h) => h.as_array().ok_or(BAD)?.clone(),
        None => vec![],
    };
    if input["featureEnabled"] != true {
        holds.push(json!({"code":"RULES_CHANGED","requiresReview":false,"message":"Announcement orchestration is paused. Revalidate this plan when enabled."}));
    }
    if plan["gateState"] == "held" && reviewed.is_none() {
        holds.extend(
            plan["holds"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .filter(|h| {
                    h["requiresReview"] != false
                        && matches!(
                            h["code"].as_str(),
                            Some(
                                "SOURCE_CHANGED"
                                    | "DESTINATION_UNAVAILABLE"
                                    | "RULES_CHANGED"
                                    | "PERMISSION_CHANGED"
                                    | "SCHEDULE_EXPIRED"
                            )
                        )
                })
                .cloned(),
        );
    }
    Ok((json!(auth), holds))
}
/// Evaluate publication, review and schedule evidence. Previously confirmed
/// content that disappears cannot silently become eligible again.
pub fn evaluate(input: &Value) -> Result<Value> {
    let plan = &input["plan"];
    check_revision(
        plan,
        positive(&input["expectedRevision"]).ok_or(STALE)?,
        None,
    )?;
    let now = &input["now"];
    at(now)?;
    if matches!(plan["gateState"].as_str(), Some("completed" | "cancelled")) {
        return Ok(plan.clone());
    }
    let (auth, holds) = reviewed_holds(input, plan)?;
    let update = |state: &str, holds: Value| {
        advance(
            plan,
            json!({"gateState":state,"holds":holds,"authorizationRevision":auth}),
            now,
        )
    };
    if !holds.is_empty() {
        return update("held", Value::Array(holds));
    }
    let publication = present(&plan["releaseId"]);
    let readiness = &input["readiness"];
    if publication && readiness["ready"] != true {
        if present(&plan["releaseReadyAt"]) {
            return update(
                "held",
                json!([{"code":"SOURCE_CHANGED","requiresReview":true,"message":"Previously confirmed collection content or its required links are unavailable. Review the remaining copies before resuming."}]),
            );
        }
        let holds=readiness.get("holds").cloned().unwrap_or_else(||json!([{"code":"PUBLICATION_PENDING","message":"Wait for authoritative publication evidence."}]));
        let blocked = holds
            .as_array()
            .ok_or(BAD)?
            .iter()
            .any(|h| h["code"] != "PUBLICATION_PENDING");
        return update(
            if blocked {
                "held"
            } else {
                "waiting_publication"
            },
            holds,
        );
    }
    let schedule = &input["schedule"];
    let state = schedule["state"].as_str();
    let ready = if plan["materialization"]["state"] == "materialized" {
        "active"
    } else {
        "ready_to_prepare"
    };
    let (gate, reasons) = match state {
        Some("held") if plan["behaviour"] == "draft" => (ready, schedule["holds"].clone()),
        Some(s @ ("held" | "waiting_parent" | "waiting_publication" | "cancelled")) => {
            (s, schedule["holds"].clone())
        }
        None if schedule.is_null() && plan["kind"] == "follow_up" => {
            return update(
                "waiting_parent",
                json!([{"code":"PARENT_NOT_SENT","message":"Resolve confirmed initial delivery before preparing this follow-up."}]),
            );
        }
        None if schedule.is_null() => (ready, json!([])),
        Some("scheduled" | "due") => (ready, json!([])),
        _ => return Err(BAD),
    };
    let mut result = update(gate, reasons)?;
    if publication && plan["releaseReadyAt"].is_null() {
        result["releaseReadyAt"] = now.clone();
    }
    if schedule.is_null() {
        result.as_object_mut().ok_or(BAD)?.remove("schedule");
    } else {
        result["schedule"] = schedule.clone();
    }
    Ok(result)
}

/// Reserve the deterministic identity once, including across a lost reply.
pub fn reserve(
    plan: &Value,
    revision: u64,
    now: &str,
    announcement: Option<&str>,
) -> Result<Value> {
    check_revision(plan, revision, None)?;
    let key = match announcement {
        Some(a) => json!(a),
        None => json!(format!("announcement:{}", id(&plan["planId"])?)),
    };
    id(&key)?;
    if !plan["materialization"].is_null() {
        if plan["materialization"]["announcementId"] != key {
            return Err(conflict(
                "Materialization already reserved another announcement identity.",
            ));
        }
        return Ok(plan.clone());
    }
    if plan["gateState"] != "ready_to_prepare" {
        return Err(fail(
            "PUBLICATION_PENDING",
            "Resolve this plan's publication and parent dependencies before preparing content.",
        ));
    }
    advance(
        plan,
        json!({"materialization":{"announcementId":key,"state":"reserved"}}),
        &json!(now),
    )
}
/// Commit this proposal atomically with the matching authoring record.
pub fn complete(plan: &Value, revision: u64, announcement: &str, now: &str) -> Result<Value> {
    check_revision(plan, revision, None)?;
    let reservation = &plan["materialization"];
    if reservation["state"] == "materialized" && reservation["announcementId"] == announcement {
        return Ok(plan.clone());
    }
    if plan["gateState"] != "ready_to_prepare"
        || reservation["announcementId"] != announcement
        || reservation["state"] != "reserved"
    {
        return Err(conflict(
            "The materialization reservation changed. Reload before completing preparation.",
        ));
    }
    let held = plan["behaviour"] == "automatic" && !plan["holds"].as_array().ok_or(BAD)?.is_empty();
    advance(
        plan,
        json!({"gateState":if held{"held"}else{"active"},"materialization":{"announcementId":announcement,"state":"materialized"}}),
        &json!(now),
    )
}

/// Close the plan to future send claims. Preserve prior authorization,
/// revision history, generation and materialization data. A host must
/// separately fence unsent jobs and retain in-flight or published evidence.
pub fn cancel(plan: &Value, expected_revision: u64, now: &str) -> Result<Value> {
    check_revision(plan, expected_revision, None)?;
    logical_row(plan)?;
    at(&json!(now))?;
    let mut closed = plan.clone();
    closed["revision"] = json!(next(&plan["revision"])?);
    closed["gateState"] = json!("cancelled");
    closed["updatedAt"] = json!(now);
    Ok(closed)
}

/// Render one authorized plan. Never expose a reservation as a public ID.
pub fn logical_row(plan: &Value) -> Result<Value> {
    let key = id(&plan["planId"])?;
    let label = match plan["gateState"].as_str() {
        Some("waiting_publication") => "Waiting for publication",
        Some("waiting_parent") => "Waiting for initial delivery",
        Some("ready_to_prepare") => "Preparing announcement",
        Some("active") if plan["behaviour"] == "draft" => "Draft for review",
        Some("active") => "Active",
        Some("held") => "Needs attention",
        Some("cancelled") => "Cancelled",
        Some("completed") => "Completed",
        _ => return Err(BAD),
    };
    let mut row = json!({"logicalRowId":key,"planId":key,"gateState":plan["gateState"],"displayStatus":label});
    if plan["materialization"]["state"] == "materialized" {
        row["announcementId"] = json!(id(&plan["materialization"]["announcementId"])?);
    }
    Ok(row)
}
