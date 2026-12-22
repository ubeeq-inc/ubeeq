//! Reconcile exactly the frozen publication copies selected by a release and
//! its links. Callers must admit only authorized, scoped observations from
//! authoritative stores. This library performs no I/O and grants no authority.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use time::OffsetDateTime;

mod evidence;
pub mod exposure;
pub mod observations;
pub mod plans;
pub use evidence::instant;
use evidence::{reason, usable_link};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidInput;
impl std::fmt::Display for InvalidInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid collection release input")
    }
}
impl std::error::Error for InvalidInput {}

/// The confirmed IDs include all verified observations, even when optional.
/// Counts refer to the union of selected copies and known link dependencies.
#[derive(Debug, PartialEq, Eq)]
pub struct Readiness<'a> {
    pub ready: bool,
    pub confirmed_result_ids: Vec<&'a str>,
    pub missing_result_ids: Vec<&'a str>,
    pub blocked_link_destinations: Vec<&'a str>,
    pub required_result_count: usize,
    pub confirmed_required_result_count: usize,
    pub expected_work_count: usize,
    pub confirmed_work_count: usize,
    pub holds: Vec<Value>,
}
impl Readiness<'_> {
    /// Exact public collection readiness response, including ordered holds.
    pub fn to_json(&self) -> Value {
        json!({
            "ready":self.ready,
            "confirmedResultIds":self.confirmed_result_ids,
            "requiredResultCount":self.required_result_count,
            "confirmedRequiredResultCount":self.confirmed_required_result_count,
            "expectedWorkCount":self.expected_work_count,
            "confirmedWorkCount":self.confirmed_work_count,
            "holds":self.holds,
        })
    }
}

fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn identity(value: &str) -> Result<&str, InvalidInput> {
    if value.is_empty()
        || trim(value) != value
        || value.encode_utf16().count() > 1000
        || value.bytes().any(|b| b < 32 || b == 127)
    {
        return Err(InvalidInput);
    }
    Ok(value)
}
fn field<'a>(row: &'a Value, k: &str) -> Result<&'a str, InvalidInput> {
    identity(row[k].as_str().ok_or(InvalidInput)?)
}

/// Stable JSON tuple used by the public destination and link contracts.
pub fn destination_key(binding: &Value) -> Result<String, InvalidInput> {
    let fields = [
        "provider",
        "accountId",
        "connectionId",
        "targetId",
        "postType",
    ]
    .map(|key| field(binding, key))
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    serde_json::to_string(&fields).map_err(|_| InvalidInput)
}

struct CopyStatus<'a> {
    work: &'a str,
    destination: String,
    reason: Option<&'static str>,
    link_available: bool,
}

#[derive(Default)]
struct Required<'a> {
    ids: Vec<&'a str>,
    seen: HashSet<&'a str>,
}
impl<'a> Required<'a> {
    fn add(&mut self, id: &'a str) {
        if self.seen.insert(id) {
            self.ids.push(id);
        }
    }
}

/// Compare each requirement with at most one observation for this release.
/// Unknown link destinations remain visible as holds. Duplicate observations
/// cannot resolve a result, irrespective of input order.
pub fn evaluate<'a>(
    release_id: &str,
    requirements: &'a [Value],
    observations: &[Value],
    rule: &Value,
    links: &'a [Value],
    now: OffsetDateTime,
) -> Result<Readiness<'a>, InvalidInput> {
    identity(release_id)?;
    let primary = match rule["mode"].as_str() {
        Some("all_required") => None,
        Some("primary_destination") => Some(rule["destinationKey"].as_str().ok_or(InvalidInput)?),
        _ => return Err(InvalidInput),
    };
    let mut evidence = HashMap::new();
    for observation in observations.iter().filter(|o| o["releaseId"] == release_id) {
        if let Some(id) = observation["resultId"].as_str() {
            evidence
                .entry(id)
                .and_modify(|row| *row = None)
                .or_insert(Some(observation));
        }
    }
    let mut required = Required::default();
    let mut confirmed_result_ids = vec![];
    let mut results = HashMap::new();
    let mut copies = HashSet::new();
    for row in requirements {
        let id = field(row, "resultId")?;
        let work = field(row, "workId")?;
        field(row, "audience")?;
        let destination = destination_key(&row["target"])?;
        match row["kind"].as_str() {
            Some("native" | "external_gallery" | "collection_forum" | "adapter") => {}
            Some("website") => {
                field(row, "deploymentRevision")?;
            }
            _ => return Err(InvalidInput),
        }
        if !copies.insert((
            field(row, "publicationId")?,
            destination.clone(),
            field(row, "contentRevision")?,
            field(row, "collectionRevision")?,
            field(row, "placementId")?,
        )) {
            return Err(InvalidInput);
        }
        let included = row["required"].as_bool().ok_or(InvalidInput)?;
        if primary.map_or(included, |key| key == destination) {
            required.add(id);
        }
        let observed = evidence.get(id).copied().flatten();
        let reason = reason(row, observed, &destination, now);
        if reason.is_none() {
            confirmed_result_ids.push(id);
        }
        let link_available = reason.is_none() && observed.is_some_and(usable_link);
        if results
            .insert(
                id,
                CopyStatus {
                    work,
                    destination,
                    reason,
                    link_available,
                },
            )
            .is_some()
        {
            return Err(InvalidInput);
        }
    }
    let mut holds = vec![];
    if required.ids.is_empty() {
        holds.push(json!({"code":"PUBLICATION_PENDING","message":"No expected publication results are selected. Review the release scope."}));
    }
    let mut blocked_link_destinations = vec![];
    for link in links {
        let label = link["label"]
            .as_str()
            .filter(|s| !trim(s).is_empty())
            .ok_or(InvalidInput)?;
        let dest = link["destinationKey"].as_str().ok_or(InvalidInput)?;
        let scope = link["resultIds"].as_array().ok_or(InvalidInput)?;
        let mut seen = HashSet::new();
        let mut available = !scope.is_empty();
        for id in scope {
            let id = id.as_str().ok_or(InvalidInput)?;
            if !seen.insert(id) {
                return Err(InvalidInput);
            }
            if let Some((&known, copy)) = results.get_key_value(id) {
                required.add(known);
                available &= copy.destination == dest && copy.link_available;
            } else {
                available = false;
            }
        }
        if !available {
            blocked_link_destinations.push(dest);
            holds.push(json!({"code":"LINK_NOT_READY","destinationKey":dest,
                "message":format!("The {label} link is not ready. Confirm its complete publication scope and durable URL.")}));
        }
    }
    let mut works = HashMap::new();
    let mut missing_result_ids = vec![];
    for &id in &required.ids {
        let copy = &results[id];
        let complete = works.entry(copy.work).or_insert(true);
        if let Some(code) = copy.reason {
            *complete = false;
            missing_result_ids.push(id);
            holds.push(json!({"code":code,"resultId":id,"destinationKey":copy.destination,
                "message":format!("Confirm publication, revision and collection placement for {}; review or retry this publication result.",copy.work)}));
        }
    }
    let confirmed_required_result_count = required.ids.len() - missing_result_ids.len();
    Ok(Readiness {
        confirmed_required_result_count,
        ready: holds.is_empty(),
        confirmed_result_ids,
        missing_result_ids,
        blocked_link_destinations,
        required_result_count: required.ids.len(),
        expected_work_count: works.len(),
        confirmed_work_count: works.values().filter(|&&done| done).count(),
        holds,
    })
}
