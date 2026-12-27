//! Immutable collection release manifests. A successful read establishes
//! completeness within a scope, never authority to publish. Callers supply
//! a trusted, activated reference and persist generations conditionally.
use super::{destination_key, field, plans::PlanError};
use serde_json::{Value, json};
use std::collections::HashSet;
use ubeeq_runtime_contracts::identity::{canonical_json, fingerprint};

pub const MAX_BYTES: usize = 240 * 1024;
const MAX_RESULTS: usize = 100;
const MAX: u64 = 9_007_199_254_740_991;
const KEYS: [&str; 4] = ["tenantId", "creatorId", "collectionId", "releaseId"];
type Result<T> = std::result::Result<T, PlanError>;
const fn invalid(message: &'static str) -> PlanError {
    PlanError {
        code: "INVALID_INPUT",
        message,
    }
}
const fn conflict(message: &'static str) -> PlanError {
    PlanError {
        code: "GENERATION_CONFLICT",
        message,
    }
}
const ID: PlanError = invalid("A bounded, nonempty identity is required.");
const DUPLICATE: PlanError =
    invalid("Release results must identify unique publication copies and exact revisions.");
const LIMIT: PlanError = invalid("Choose a positive manifest generation and bounded chunk limits.");
const TOO_LARGE: PlanError = invalid("A publication result exceeds the manifest item bound.");
const INCOMPLETE: PlanError = conflict(
    "The release manifest generation is incomplete. Reconcile staged chunks before activation.",
);
const CORRUPT: PlanError =
    conflict("The release manifest is stale, corrupt or belongs to another scope.");
const CHANGED: PlanError =
    conflict("The manifest checksum or result count changed. Reconcile before activation.");

#[derive(Default)]
pub(super) struct Requirements<'a> {
    ids: HashSet<&'a str>,
    copies: HashSet<(&'a str, String, &'a str, &'a str, &'a str)>,
}

impl<'a> Requirements<'a> {
    pub(super) fn check(&mut self, row: &'a Value) -> Result<(&'a str, String)> {
        let get = |key| field(row, key).map_err(|_| ID);
        let id = get("resultId")?;
        let publication = get("publicationId")?;
        get("workId")?;
        let content = get("contentRevision")?;
        let collection = get("collectionRevision")?;
        let placement = get("placementId")?;
        get("audience")?;
        let destination = destination_key(&row["target"]).map_err(|_| ID)?;
        if !self.ids.insert(id)
            || !self.copies.insert((
                publication,
                destination.clone(),
                content,
                collection,
                placement,
            ))
            || !row["required"].is_boolean()
            || !matches!(
                row["kind"].as_str(),
                Some("native" | "website" | "external_gallery" | "collection_forum" | "adapter")
            )
        {
            return Err(DUPLICATE);
        }
        if row["kind"] == "website" {
            field(row, "deploymentRevision").map_err(|_| ID)?;
        }
        Ok((id, destination))
    }
}
fn validate(rows: &[Value]) -> Result<()> {
    let mut requirements = Requirements::default();
    for row in rows {
        requirements.check(row)?;
    }
    Ok(())
}
fn scope(v: &Value) -> Result<()> {
    for key in KEYS {
        field(v, key).map_err(|_| ID)?;
    }
    Ok(())
}
fn integer(v: &Value) -> Option<u64> {
    v.as_f64()
        .filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= MAX as f64)
        .map(|n| n as u64)
}
fn limit(input: &Value, key: &str, default: usize) -> Result<usize> {
    if input[key].is_null() {
        return Ok(default);
    }
    integer(&input[key])
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(LIMIT)
}
fn chunk(base: &Value, index: usize, rows: &[Value]) -> Value {
    let mut value = base.clone();
    value["index"] = json!(index);
    value["requirements"] = json!(rows);
    value["checksumSha256"] = json!(fingerprint(&value));
    value
}
fn checksum(chunks: &[Value]) -> String {
    fingerprint(&Value::Array(
        chunks.iter().map(|p| p["checksumSha256"].clone()).collect(),
    ))
}

/// Construct the original reference and ordered parts. Chunk limits include
/// the envelope, index, separators and checksum as encoded by JSON.stringify.
pub fn prepare(request: &Value) -> Result<Value> {
    scope(request)?;
    let rows = request["requirements"].as_array().ok_or(DUPLICATE)?;
    validate(rows)?;
    let generation = integer(&request["generation"])
        .filter(|n| *n > 0)
        .ok_or(LIMIT)?;
    let bytes = limit(request, "maximumChunkBytes", MAX_BYTES)?;
    let count = limit(request, "maximumChunkResults", MAX_RESULTS)?;
    if !(1024..=MAX_BYTES).contains(&bytes) || !(1..=MAX_RESULTS).contains(&count) {
        return Err(LIMIT);
    }
    let mut base = json!({"schemaVersion":1,"generation":generation});
    for key in KEYS {
        base[key] = request[key].clone();
    }
    let overhead = |index| canonical_json(&chunk(&base, index, &[])).len();
    let mut chunks = vec![];
    let mut start = 0;
    let mut size = overhead(0);
    // Encode each candidate once. Re-encoding each growing prefix makes
    // the cost of planning unnecessarily sensitive to the chunk limit.
    for (i, row) in rows.iter().enumerate() {
        let length = canonical_json(row).len();
        if i > start && (i - start == count || size + 1 + length > bytes) {
            chunks.push(chunk(&base, chunks.len(), &rows[start..i]));
            start = i;
            size = overhead(chunks.len());
        }
        size += length + usize::from(i != start);
        if size > bytes {
            return Err(TOO_LARGE);
        }
    }
    if start < rows.len() {
        chunks.push(chunk(&base, chunks.len(), &rows[start..]));
    }
    let reference = json!({"generation":generation,"chunkCount":chunks.len(),"resultCount":rows.len(),"checksumSha256":checksum(&chunks)});
    Ok(json!({"reference":reference,"chunks":chunks}))
}

/// Read one activated generation. Reject mixed scopes and duplicate copies
/// even when each supplied chunk has a valid checksum.
pub fn read(owner: &Value, reference: &Value, mut chunks: Vec<Value>) -> Result<Vec<Value>> {
    scope(owner)?;
    let generation = integer(&reference["generation"])
        .filter(|n| *n > 0)
        .ok_or(INCOMPLETE)?;
    let count = integer(&reference["resultCount"]).ok_or(INCOMPLETE)?;
    if integer(&reference["chunkCount"]) != Some(chunks.len() as u64) {
        return Err(INCOMPLETE);
    }
    chunks.sort_unstable_by_key(|p| integer(&p["index"]));
    let mut rows = Vec::new();
    let mut hashes = Vec::with_capacity(chunks.len());
    for (index, mut part) in chunks.into_iter().enumerate() {
        if integer(&part["schemaVersion"]) != Some(1)
            || integer(&part["index"]) != Some(index as u64)
            || integer(&part["generation"]) != Some(generation)
            || KEYS.iter().any(|&key| part[key] != owner[key])
            || canonical_json(&part).len() > MAX_BYTES
        {
            return Err(CORRUPT);
        }
        let hash = part
            .as_object_mut()
            .and_then(|m| m.remove("checksumSha256"))
            .ok_or(CORRUPT)?;
        if hash != fingerprint(&part) {
            return Err(CORRUPT);
        }
        hashes.push(hash);
        rows.append(part["requirements"].as_array_mut().ok_or(CORRUPT)?);
    }
    if rows.len() as u64 != count
        || reference["checksumSha256"] != fingerprint(&Value::Array(hashes))
    {
        return Err(CHANGED);
    }
    validate(&rows)?;
    Ok(rows)
}
