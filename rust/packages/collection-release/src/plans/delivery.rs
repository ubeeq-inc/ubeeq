//! Durable destination-step preconditions. A host must claim the exact
//! stored step with the original authorization and current generation.
use super::*;
use std::collections::HashSet;

/// Check the last read set immediately before claiming a delivery. The
/// host supplies every authorization bit, the exact step and the clock.
pub fn check_send(input: &Value) -> Result<()> {
    let plan = &input["plan"];
    let step = &input["step"];
    check_revision(
        plan,
        positive(&input["expectedRevision"]).ok_or(STALE)?,
        Some(positive(&input["expectedGeneration"]).ok_or(STALE)?),
    )?;
    if input["featureEnabled"] != true
        || plan["gateState"] != "active"
        || plan["behaviour"] != "automatic"
        || plan["materialization"]["state"] != "materialized"
        || step["generation"] != plan["generation"]
        || step["state"] != "pending"
    {
        return Err(conflict(
            "This delivery is paused, replaced, already claimed or awaiting explicit send authorization.",
        ));
    }
    if input["authorizationValid"] != true {
        return Err(fail(
            "PERMISSION_CHANGED",
            "Review Creator and destination authorization before sending.",
        ));
    }
    if input["sourceAvailable"] != true || input["policyAllowed"] != true {
        return Err(fail(
            "SOURCE_CHANGED",
            "Review source availability and policy before sending.",
        ));
    }
    if input["linksAvailable"] != true {
        return Err(fail(
            "LINK_NOT_READY",
            "Restore required content links before sending.",
        ));
    }
    let due = at(&step["dueAt"])?;
    let now = at(&input["now"])?;
    if due > now {
        return Err(fail(
            "PUBLICATION_PENDING",
            "This delivery is not due. Retain its durable due-index entry.",
        ));
    }
    if plan["schedule"]["state"] == "held" || !plan["holds"].as_array().ok_or(BAD)?.is_empty() {
        return Err(fail(
            "REVIEW_REQUIRED",
            "Resolve the announcement's holds before sending.",
        ));
    }
    if let Some(limit) = late_limit(&plan["latePolicy"])?
        && (now - due).whole_milliseconds() > i128::from(limit)
    {
        return Err(fail(
            "SCHEDULE_EXPIRED",
            "The saved maximum lateness has passed. Review a new delivery time.",
        ));
    }
    Ok(())
}

fn distinct(rows: &[Value], key: &str) -> bool {
    let mut seen = HashSet::new();
    rows.iter().all(|r| {
        r[key]
            .as_str()
            .is_some_and(|s| !s.is_empty() && seen.insert(s))
    })
}

/// Return the successor plan, current steps and retained cancellation
/// evidence. Apply all three conditionally in a single commit.
pub fn replace_unsent(input: &Value) -> Result<Value> {
    let plan = &input["plan"];
    check_revision(
        plan,
        positive(&input["expectedRevision"]).ok_or(STALE)?,
        Some(positive(&input["expectedGeneration"]).ok_or(STALE)?),
    )?;
    let current = input["steps"].as_array().ok_or(BAD)?;
    let replacements = input["replacements"].as_array().ok_or(BAD)?;
    let used: HashSet<_> = current.iter().map(|v| v["deliveryId"].as_str()).collect();
    if matches!(plan["gateState"].as_str(), Some("cancelled" | "completed"))
        || replacements.is_empty()
        || !distinct(replacements, "logicalStepId")
        || !distinct(current, "logicalStepId")
        || !distinct(replacements, "deliveryId")
        || replacements
            .iter()
            .any(|r| used.contains(&r["deliveryId"].as_str()))
    {
        return Err(conflict(
            "Select distinct, eligible unsent destination steps.",
        ));
    }
    let by_step: HashMap<_, _> = current
        .iter()
        .filter_map(|s| Some((s["logicalStepId"].as_str()?, s)))
        .collect();
    let mut changes = HashMap::new();
    for change in replacements {
        at(&change["dueAt"])?;
        id(&change["contentRevision"])?;
        id(&change["deliveryId"])?;
        let key = change["logicalStepId"].as_str().ok_or(BAD)?;
        let step = by_step.get(key).copied();
        if !step.is_some_and(|s| {
            s["generation"] == plan["generation"]
                && matches!(s["state"].as_str(), Some("pending" | "failed"))
        }) {
            let code = if step.is_some_and(|s| s["state"] == "needs_reconciliation") {
                "OUTCOME_UNKNOWN"
            } else {
                "GENERATION_CONFLICT"
            };
            return Err(fail(
                code,
                "A selected delivery is sent, sending, unresolved or replaced. Reload its current state before editing.",
            ));
        }
        changes.insert(key, change);
    }
    if current.iter().any(|s| {
        matches!(
            s["state"].as_str(),
            Some("sending" | "needs_reconciliation")
        ) || s["state"] == "pending"
            && !changes.contains_key(s["logicalStepId"].as_str().unwrap_or_default())
    }) {
        return Err(conflict(
            "Replace all pending requests together after any in-flight or unknown outcomes are resolved.",
        ));
    }
    let generation = next(&plan["generation"])?;
    let mut superseded = Vec::new();
    let mut steps = current.clone();
    for step in &mut steps {
        let Some(replacement) = changes.get(step["logicalStepId"].as_str().ok_or(BAD)?) else {
            continue;
        };
        let mut old = step.clone();
        old["state"] = json!("cancelled");
        superseded.push(old);
        step["supersedesDeliveryId"] = step["deliveryId"].clone();
        for field in ["deliveryId", "dueAt", "contentRevision"] {
            step[field] = replacement[field].clone();
        }
        step["generation"] = json!(generation);
        step["state"] = json!("pending");
        step.as_object_mut().ok_or(BAD)?.remove("sentAt");
    }
    let updated = advance(plan, json!({"generation":generation}), &input["now"])?;
    Ok(json!({"plan":updated,"steps":steps,"superseded":superseded}))
}

/// Compute the state of exactly the expected logical destinations. A missing
/// or duplicated handoff is a failure. A provider draft is not a publication.
pub fn aggregate(expected: &[&str], steps: &[Value]) -> &'static str {
    let selected: HashSet<_> = expected.iter().copied().collect();
    if expected.is_empty() || selected.len() != expected.len() || !distinct(steps, "logicalStepId")
    {
        return "failed";
    }
    let states: Vec<_> = steps
        .iter()
        .filter(|s| {
            s["logicalStepId"]
                .as_str()
                .is_some_and(|k| selected.contains(k))
        })
        .map(|s| s["state"].as_str().unwrap_or_default())
        .collect();
    if states.len() != expected.len() {
        return "failed";
    }
    if states
        .iter()
        .all(|s| matches!(*s, "published" | "provider_draft"))
    {
        "sent"
    } else if states.iter().all(|s| *s == "cancelled") {
        "cancelled"
    } else if states.contains(&"published") {
        "partially_sent"
    } else if states
        .iter()
        .any(|s| matches!(*s, "failed" | "needs_reconciliation"))
    {
        "failed"
    } else {
        "queued"
    }
}
