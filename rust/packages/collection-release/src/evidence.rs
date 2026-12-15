use super::{destination_key, trim};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ubeeq_announcement_templates::durable_url;

/// An explicit timezone and a valid civil timestamp with at most millisecond
/// precision are required. Reject leap seconds even if a parser could clamp one.
pub fn instant(value: &str) -> Option<OffsetDateTime> {
    let bytes = value.as_bytes();
    if !(20..=29).contains(&bytes.len())
        || bytes[10] != b'T'
        || bytes[17..19] == *b"60"
        || value.ends_with('z')
    {
        return None;
    }
    let zone = if value.ends_with('Z') { 1 } else { 6 };
    let civil = value.get(..bytes.len() - zone)?;
    if civil.len() != 19 && (!(21..=23).contains(&civil.len()) || bytes[19] != b'.') {
        return None;
    }
    OffsetDateTime::parse(value, &Rfc3339).ok()
}

pub(super) fn usable_link(observed: &Value) -> bool {
    observed["evidence"]["durableUrl"]
        .as_str()
        .is_some_and(durable_url)
}

const PENDING: &str = "PUBLICATION_PENDING";
pub(super) fn reason(
    expected: &Value,
    observed: Option<&Value>,
    destination: &str,
    now: OffsetDateTime,
) -> Option<&'static str> {
    let Some(row) = observed else {
        return Some(PENDING);
    };
    if ["publicationId", "workId"]
        .iter()
        .any(|&key| expected[key] != row[key])
    {
        return Some("SOURCE_CHANGED");
    }
    let Ok(key) = destination_key(&row["target"]) else {
        return Some(PENDING);
    };
    if key != destination
        || [
            "contentRevision",
            "collectionRevision",
            "placementId",
            "audience",
        ]
        .iter()
        .any(|&k| expected[k] != row[k])
    {
        return Some("SOURCE_CHANGED");
    }
    match row["state"].as_str() {
        Some("failed") => Some("PUBLICATION_FAILED"),
        Some("unknown") => Some("OUTCOME_UNKNOWN"),
        Some("unsupported") => Some("DESTINATION_UNAVAILABLE"),
        Some("confirmed") if confirmed(expected, row, now) => None,
        _ => Some(PENDING),
    }
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !trim(s).is_empty())
}

fn confirmed(expected: &Value, row: &Value, now: OffsetDateTime) -> bool {
    let evidence = &row["evidence"];
    let (Some(observed), Some(published)) = (
        row["observedAt"].as_str().and_then(instant),
        evidence["publishedAt"].as_str().and_then(instant),
    ) else {
        return false;
    };
    if observed > now
        || published > observed
        || evidence
            .get("availableAt")
            .is_some_and(|v| v.as_str().and_then(instant).is_none_or(|at| at > now))
        || expected["kind"] != evidence["kind"]
        || !nonempty(&evidence["reference"])
        || ["publicationLive", "placementConfirmed", "audienceAvailable"]
            .iter()
            .any(|&key| evidence[key] != true)
    {
        return false;
    }
    match expected["kind"].as_str() {
        Some("website") => {
            evidence["activeDeploymentRevision"] == expected["deploymentRevision"]
                && usable_link(row)
        }
        Some("collection_forum") => {
            evidence["requiredMessagesConfirmed"] == true
                && evidence["remoteIds"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty() && ids.iter().all(nonempty))
        }
        Some("adapter") => evidence["revisionCompletionSupported"] == true,
        _ => true,
    }
}
