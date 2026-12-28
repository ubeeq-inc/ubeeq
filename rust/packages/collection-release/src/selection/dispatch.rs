//! Validate the exact set of source writes delegated by the editor.
//! The worker still checks the current grant and saved website review.
use super::*;
pub(super) mod worker;

enum Phase<'a> {
    Proposal {
        works: &'a HashMap<&'a str, &'a Value>,
        sites: &'a Sites<'a>,
    },
    // Only reached with the exact operation checksum and active
    // manifest. Live authority and website bindings remain host checks.
    Saved,
}

const SCOPE: PlanError =
    invalid("Publication dispatch must use exact reviewed Work and destination rows.");
const NATIVE: PlanError =
    invalid("Review a configured native collection destination before dispatching publication.");
const SITE: PlanError = invalid("Use the exact saved website publication review.");
const DUPLICATE: PlanError = invalid("Each reviewed publication row must have one dispatch owner.");

fn short<'a>(value: &'a Value, id: &str) -> Result<&'a str> {
    key(value, id)
        .ok()
        .filter(|s| s.encode_utf16().count() <= 500)
        .ok_or(SITE)
}

pub(super) fn validate(
    input: &Value,
    works: &HashMap<&str, &Value>,
    rows: &[Value],
    sites: &Sites<'_>,
) -> Result<Vec<Value>> {
    let Some(source) = input.get("sourceOperations") else {
        return Ok(vec![]);
    };
    check(source, rows, Phase::Proposal { works, sites })
}

fn check(source: &Value, rows: &[Value], phase: Phase<'_>) -> Result<Vec<Value>> {
    let operations = source
        .as_array()
        .filter(|a| a.len() <= LIMIT)
        .ok_or(invalid("Choose a bounded set of publication operations."))?;
    let mut native = HashSet::new();
    let mut website = HashMap::new();
    for row in rows.iter().filter(|row| row["required"] == true) {
        let work = key(row, "workId")?;
        match row["kind"].as_str() {
            Some("native") => {
                native.insert(work);
            }
            Some("website") => {
                let target = key(&row["target"], "targetId")?;
                let address = (target, key(row, "placementId")?);
                let record = match phase {
                    Phase::Proposal { sites, .. } => {
                        Some(sites.get(&address).ok_or(SITE)?.records.target)
                    }
                    Phase::Saved => None,
                };
                if website
                    .insert(key(row, "publicationId")?, (work, record))
                    .is_some()
                {
                    return Err(SITE);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    let mut assigned = HashSet::new();
    let mut writes = HashSet::new();
    for op in operations {
        let ids = list(op, "workIds").map_err(|_| SCOPE)?;
        let selected = strings(ids).map_err(|_| SCOPE)?;
        if selected.is_empty()
            || selected.len() != ids.len()
            || matches!(phase,Phase::Proposal{works,..} if !selected.iter().all(|w| works.contains_key(*w)))
        {
            return Err(SCOPE);
        }
        let keys = list(op, "rowKeys").map_err(|_| SCOPE)?;
        if keys.is_empty() || keys.len() + assigned.len() > LIMIT {
            return Err(SCOPE);
        }
        for row in keys {
            let id = row
                .as_str()
                .and_then(|s| identity(s).ok())
                .filter(|s| s.encode_utf16().count() <= 500)
                .ok_or(SCOPE)?;
            if !assigned.insert(id) {
                return Err(DUPLICATE);
            }
        }
        let clean = match op["kind"].as_str() {
            Some("native") => {
                if !matches!(op["visibility"].as_str(), Some("public" | "unlisted"))
                    || !selected.is_subset(&native)
                {
                    return Err(NATIVE);
                }
                for work in selected {
                    if !writes.insert(("native", work)) {
                        return Err(DUPLICATE);
                    }
                    if matches!(phase,Phase::Proposal{works,..} if !works[work]["fieldMetadata"].is_null() && works[work]["fieldMetadata"] != false)
                    {
                        return Err(PlanError {
                            code: "REVIEW_REQUIRED",
                            message: "Review native metadata choices in the Work publishing flow.",
                        });
                    }
                }
                json!({"kind":"native","workIds":ids,"rowKeys":keys,"visibility":op["visibility"]})
            }
            Some("website") => {
                let r = &op["review"];
                let owner = short(r, "ownerId")?;
                let site = short(r, "websiteId")?;
                let plan = short(r, "planId")?;
                let fingerprint = short(r, "fingerprint")?;
                let publications = list(r, "publicationIds").map_err(|_| SITE)?;
                if publications.len() > LIMIT {
                    return Err(SITE);
                }
                let mut covered = HashSet::new();
                for value in publications {
                    let id = value.as_str().ok_or(SITE)?;
                    let (work, target) = website.get(id).copied().ok_or(SITE)?;
                    if !selected.contains(work)
                        || target.is_some_and(|record| {
                            record["workspaceId"] != owner || record["websiteId"] != site
                        })
                    {
                        return Err(SITE);
                    }
                    if !writes.insert(("website", id)) {
                        return Err(DUPLICATE);
                    }
                    covered.insert(work);
                }
                if covered != selected {
                    return Err(SITE);
                }
                json!({"kind":"website","workIds":ids,"rowKeys":keys,"review":{
                    "ownerId":owner,"websiteId":site,"planId":plan,"fingerprint":fingerprint,"publicationIds":publications
                }})
            }
            _ => {
                return Err(invalid(
                    "This source dispatch adapter requires its normal publication review.",
                ));
            }
        };
        result.push(clean);
    }
    Ok(result)
}
