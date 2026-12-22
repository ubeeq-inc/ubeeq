use super::*;
use std::collections::{HashMap, HashSet};
fn key(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(stale)
}

/// Check transitively, across all fields. Iteration avoids recursion on
/// large retained graphs and terminates even with pre-existing cycles.
fn reaches(routes: &[Value], start: &str, target: &str) -> Result<bool> {
    let mut edges: HashMap<&str, Vec<&str>> = HashMap::new();
    for route in routes {
        edges
            .entry(key(&route["from"])?)
            .or_default()
            .push(key(&route["to"])?);
    }
    let mut pending = vec![start];
    let mut seen = HashSet::new();
    while let Some(point) = pending.pop() {
        if point == target {
            return Ok(true);
        }
        if seen.insert(point)
            && let Some(next) = edges.get(point)
        {
            pending.extend(next.iter().copied());
        }
    }
    Ok(false)
}

/// Compute the replacement graph. Pausing a route retains its reservation.
/// Only detaching or changing it to a relationship releases the old writer.
pub fn reserve_metadata_route(
    graph: &Value,
    collection_id: &str,
    connection: &Value,
    tenant_id: &str,
) -> Result<Value> {
    let id = key(&connection["id"])?;
    let mut routes = Vec::new();
    for row in graph["routes"].as_array().ok_or_else(stale)? {
        if key(&row["connectionId"])? != id {
            routes.push(row.clone());
        } else if row["collectionId"] != collection_id {
            return Err(stale());
        }
    }
    let role = key(&connection["role"])?;
    if connection["lifecycle"] != "DETACHED" && role != "RELATED" {
        let endpoint = key(&connection["endpoint"]["identity"])?;
        let fields = selected_fields(&connection["fields"])?;
        if role == "DESTINATION" {
            for route in &routes {
                if route["role"] == "DESTINATION"
                    && route["to"] == endpoint
                    && selected_fields(&route["fields"])?
                        .iter()
                        .any(|f| fields.contains(f))
                {
                    return Err(Error::new(
                        "destination_writer_exists",
                        "Another collection already manages these destination fields.",
                    ));
                }
            }
        }
        let native = format!("native:{tenant_id}:{collection_id}");
        let (from, to) = match role {
            "SOURCE" => (endpoint, native.as_str()),
            "DESTINATION" => (native.as_str(), endpoint),
            _ => return Err(Error::invalid("Choose a metadata relationship role.")),
        };
        if reaches(&routes, to, from)? {
            return Err(Error::new(
                "cycle_detected",
                "This configuration would create a metadata update cycle.",
            ));
        }
        routes.push(
            json!({"connectionId":id,"collectionId":collection_id,"from":from,"to":to,
            "fields":connection["fields"],"role":role}),
        );
    }
    Ok(json!({"revision":increment(&graph["revision"])?,"routes":routes}))
}

/// Validate identity and version arithmetic. The storage adapter must
/// still condition the write on these expected revisions and authority.
pub fn validate_metadata_commit(input: &Value) -> Result<()> {
    if !input["expectedRevision"].is_u64()
        || input["state"]["revision"] != increment(&input["expectedRevision"])?
    {
        return Err(stale());
    }
    let collection = &input["collection"];
    if !collection.is_null()
        && (["collectionId", "tenantId", "creatorId"]
            .iter()
            .any(|k| !input[*k].is_string() || input[*k] != collection[*k])
            || !input["expectedCollectionRevision"].is_u64()
            || collection["revision"] != increment(&input["expectedCollectionRevision"])?)
    {
        return Err(Error::new(
            "stale_revision",
            "Collection ownership or revision changed.",
        ));
    }
    if !input["graph"].is_null()
        && input["graph"]["revision"] != increment(&input["expectedGraphRevision"])?
    {
        return Err(Error::new(
            "stale_revision",
            "Metadata route ownership changed.",
        ));
    }
    Ok(())
}
