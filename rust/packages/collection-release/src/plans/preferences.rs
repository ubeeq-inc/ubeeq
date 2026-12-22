//! Validate a saved announcement preference set before advancing a plan.
//! Selection is structural. Current delivery rights, release evidence and
//! write preconditions must still be checked by the host.
use super::{MAX, PlanError, Result, id, invalid, late_limit};
use crate::{destination_key, identity};
use serde_json::Value;
use std::collections::HashSet;
use ubeeq_announcement_templates::{validate_template, validate_text};
mod inheritance;
mod timing;
pub use inheritance::{ResolutionError, defaults, resolve};

const DESTINATIONS: PlanError =
    invalid("Select distinct announcement destinations before enabling this trigger.");
const MEDIA: PlanError = invalid("Select a bounded set of distinct managed preview assets.");
const TEMPLATE: PlanError = invalid("Choose a valid announcement template.");
const ID: PlanError = invalid("A bounded, nonempty identity is required.");
const PLAN: PlanError = invalid("Invalid plan identity, revision or destination scope.");

fn destinations(rows: &Value, active: bool) -> Result<HashSet<String>> {
    let rows = rows.as_array().ok_or(DESTINATIONS)?;
    let mut keys = HashSet::new();
    for entry in rows {
        keys.insert(destination_key(&entry["binding"]).map_err(|_| ID)?);
    }
    if (active && rows.is_empty()) || rows.len() > 100 || keys.len() != rows.len() {
        return Err(DESTINATIONS);
    }
    Ok(keys)
}

fn captions(value: &Value) -> Result<()> {
    for text in std::iter::once(&value["altText"]).chain(value.get("caption")) {
        validate_text(text.as_str().ok_or(TEMPLATE)?).map_err(|_| {
            invalid("Use fixed {{variable.name}} substitutions without expressions.")
        })?;
    }
    Ok(())
}

fn media(value: &Value) -> Result<()> {
    match value["mode"].as_str() {
        Some("none") => Ok(()),
        Some("cover") => captions(value),
        Some("managed_previews") => {
            let assets = value["assets"]
                .as_array()
                .filter(|a| (1..=50).contains(&a.len()))
                .ok_or(MEDIA)?;
            let mut seen = HashSet::new();
            for asset in assets {
                if !seen.insert(id(&asset["assetId"])?) {
                    return Err(MEDIA);
                }
                captions(asset)?;
            }
            Ok(())
        }
        _ => Err(invalid("Select a cover, managed previews, or no media.")),
    }
}

/// Check a per-destination schedule with the same rules as a full trigger.
/// This does not select a destination or grant permission to send.
pub fn validate_schedule(timing: &Value, late_policy: &Value) -> Result<()> {
    timing::validate(timing)?;
    late_limit(late_policy)?;
    Ok(())
}

fn common(row: &Value, active: bool) -> Result<HashSet<String>> {
    validate_template(&row["template"]).map_err(|_| TEMPLATE)?;
    let keys = destinations(&row["destinations"], active)?;
    media(&row["media"])?;
    validate_schedule(&row["timing"], &row["latePolicy"])?;
    Ok(keys)
}

fn overrides(template: &Value, keys: &HashSet<String>, message: &'static str) -> Result<()> {
    for field in ["destinationOverrides", "destinationCustomizations"] {
        if let Some(map) = template[field].as_object()
            && map.keys().any(|k| !keys.contains(k))
        {
            return Err(invalid(message));
        }
    }
    Ok(())
}

fn trigger(row: &Value) -> Result<()> {
    let active = match row["behaviour"].as_str() {
        Some("off") => false,
        Some("draft" | "automatic") => true,
        _ => {
            return Err(invalid(
                "Choose off, draft or automatic announcement behaviour.",
            ));
        }
    };
    let keys = common(row, active)?;
    match row["completion"]["mode"].as_str() {
        Some("all_required") => (),
        Some("primary_destination") => {
            id(&row["completion"]["destinationKey"])?;
        }
        _ => return Err(invalid("Choose a publication completion rule.")),
    }
    let links = &row["links"];
    let primary = links.get("primary").filter(|v| !v.is_null());
    if active && primary.is_none() {
        return Err(invalid(
            "Choose the primary content destination before enabling announcements.",
        ));
    }
    let secondary = links["secondary"].as_array().ok_or(ID)?;
    for link in primary
        .into_iter()
        .chain(secondary.iter().filter(|v| !v.is_null()))
    {
        id(&link["destinationKey"])?;
        id(&link["label"])?;
    }
    overrides(
        &row["template"],
        &keys,
        "Template overrides must identify a selected announcement destination.",
    )?;
    let follow = &row["followUp"];
    if follow.is_null() {
        return Ok(());
    }
    let enabled = follow["enabled"].as_bool().ok_or(DESTINATIONS)?;
    let later = common(follow, enabled)?;
    overrides(
        &follow["template"],
        &later,
        "Follow-up template overrides must identify a selected follow-up destination.",
    )?;
    let anchor = &follow["timing"]["anchor"];
    let allowed = match anchor["mode"].as_str() {
        Some("first_successful_initial_delivery") => true,
        Some("corresponding_destination") => !enabled || later.is_subset(&keys),
        Some("parent_destination") => {
            !enabled
                || anchor["destinationKey"]
                    .as_str()
                    .is_some_and(|key| keys.contains(key))
        }
        _ => false,
    };
    if !allowed {
        return Err(invalid(
            "Choose a valid initial delivery anchor for every follow-up destination.",
        ));
    }
    Ok(())
}

/// Check both triggers, including the saved configuration of disabled ones.
pub fn validate(settings: &Value) -> Result<()> {
    if settings["schemaVersion"] != 1 {
        return Err(invalid("Unsupported announcement preferences version."));
    }
    trigger(&settings["initial"])?;
    trigger(&settings["additions"])
}

/// Validate the existing plan against its trusted storage envelope before
/// incrementing both revisions. This does not perform a conditional write.
pub fn validate_projection_source(
    tenant: &str,
    creator: &str,
    plan_id: &str,
    revision: u64,
    plan: &Value,
) -> Result<()> {
    if [tenant, creator, plan_id]
        .iter()
        .any(|key| identity(key).is_err())
        || plan["tenantId"] != tenant
        || plan["creatorId"] != creator
        || plan["planId"] != plan_id
        || plan["revision"] != revision
        || !(1..MAX).contains(&revision)
        || plan["schemaVersion"] != 1
        || !matches!(plan["generation"].as_u64(), Some(1..=MAX))
        || plan["destinationSteps"]
            .as_array()
            .is_none_or(|steps| steps.len() > 20)
        || !matches!(plan["trigger"].as_str(), Some("initial" | "additions"))
        || !plan["effectivePreferences"].is_object()
    {
        return Err(PLAN);
    }
    validate(&plan["effectivePreferences"]["settings"])
}
