use super::{
    Catalogue, Change, Error, Failure, HashMap, HashSet, Record, Result, Value, bound_target,
    conflict, error, held, identifier, json, list, next_revision, revision, scoped, text,
};

pub(super) fn cycle() -> Failure {
    error(
        409,
        "hierarchy_cycle",
        "A Volume cannot contain itself, directly or through another Volume.",
    )
}

fn active(v: &Value) -> bool {
    v["deletedAt"].is_null()
        && v["archivedAt"].is_null()
        && !matches!(v["status"].as_str(), Some("archived" | "deleted"))
        && v["managementState"] != "archived"
}
fn work(view: &impl Catalogue, id: &str) -> Result<Value> {
    let w = view
        .read(Record::Work, identifier(id)?)?
        .filter(|w| w["workId"] == id && scoped(view, w) && active(w))
        .ok_or_else(|| held("A child Work is unavailable."))?;
    Ok(json!({"id":id,"kind":"work","revision":revision(&w["revision"])?}))
}

fn parents(v: &Value) -> Result<&[Value]> {
    if v["volumeIds"].is_null() {
        Ok(&[])
    } else {
        Ok(list(&v["volumeIds"])?)
    }
}

// Check the entire proposed graph before returning any write. Use explicit
// enter/leave frames so imported deep hierarchies cannot exhaust the stack.
pub(super) fn validate(rows: &HashMap<String, Value>) -> Result<()> {
    let mut done = HashSet::new();
    for root in rows.keys() {
        let mut path = HashSet::new();
        let mut stack = vec![(root.as_str(), false)];
        while let Some((id, leave)) = stack.pop() {
            if leave {
                path.remove(id);
                done.insert(id);
                continue;
            }
            if done.contains(id) {
                continue;
            }
            if !path.insert(id) {
                return Err(cycle());
            }
            let row = rows.get(id).ok_or_else(conflict)?;
            stack.push((id, true));
            for link in parents(row)? {
                let parent = identifier(text(link)?)?;
                if !rows
                    .get(parent)
                    .is_some_and(|v| v["type"] == "volume" && active(v))
                {
                    return Err(held(
                        "Choose an active Volume owned by this Creator Identity.",
                    ));
                }
                stack.push((parent, false));
            }
        }
    }
    Ok(())
}

fn save(
    view: &impl Catalogue,
    state: &mut Value,
    collection: &Value,
    members: Option<Vec<Value>>,
    out: &mut Vec<Change>,
) -> Result<()> {
    let expected = revision(&state["revision"])?;
    state["revision"] = json!(next_revision(&state["revision"])?);
    let previous = revision(&collection["revision"])?
        .checked_sub(1)
        .ok_or_else(conflict)?;
    let mut input = json!({"tenantId":view.scope().tenant,"creatorId":view.scope().creator,
        "expectedRevision":expected,"state":state,"collection":collection,"expectedCollectionRevision":previous});
    if let Some(items) = members {
        input["members"] = Value::Array(items);
    }
    out.push(Change::Organize { input });
    Ok(())
}

fn hierarchy(
    view: &impl Catalogue,
    draft: &mut Value,
    parent: &Value,
    rows: &mut HashMap<String, Value>,
    ids: &[String],
    state: &mut Value,
    out: &mut Vec<Change>,
) -> Result<()> {
    let root = text(&parent["collectionId"])?;
    let mut chosen = HashSet::new();
    let mut children = list(&draft["hierarchy"]["children"])?.to_vec();
    for r in &children {
        if r["kind"] != "collection" || !chosen.insert(text(&r["id"])?) {
            return Err(conflict());
        }
        let entry = bound_target(view, r)?;
        if r["id"] == root {
            return Err(error(
                409,
                "hierarchy_cycle",
                "A Volume cannot contain itself.",
            ));
        }
        if rows.get(text(&r["id"])?) != Some(&entry) {
            return Err(conflict());
        }
    }
    for id in ids {
        if id == root {
            continue;
        }
        let child = rows.get_mut(id).ok_or_else(conflict)?;
        let old = parents(child)?;
        let selected = chosen.contains(id.as_str());
        if selected == old.iter().any(|p| p == root) {
            continue;
        }
        if !active(child) {
            return Err(conflict());
        }
        let mut next = old
            .iter()
            .filter(|v| *v != root)
            .cloned()
            .collect::<Vec<_>>();
        if selected {
            next.push(json!(root));
        }
        child["volumeIds"] = Value::Array(next);
        let previous = child.get("revision").cloned().unwrap_or(json!(0));
        child["revision"] = json!(next_revision(&previous)?);
        child["updatedAt"] = parent["updatedAt"].clone();
        if out.len() >= 25 {
            return Err(error(
                409,
                "preparation_too_large",
                "Review up to 25 hierarchy changes together.",
            ));
        }
        save(view, state, child, None, out)?;
    }
    for r in &mut children {
        let child = rows.get(text(&r["id"])?).ok_or_else(conflict)?;
        r["revision"] = child.get("revision").cloned().unwrap_or(json!(0));
    }
    draft["hierarchy"] = json!({"children":children,"state":"applied"});
    Ok(())
}

// The editor accepts only ASCII identifiers. Match its punctuation ordering
// and compare case only after comparing the complete folded identifier.
pub(in crate::commands) fn collation(s: &str) -> (Vec<u8>, Vec<bool>) {
    (
        s.bytes()
            .map(|b| match b {
                b'_' => 0,
                b'-' => 1,
                _ => b.to_ascii_lowercase(),
            })
            .collect(),
        s.bytes().map(|b| b.is_ascii_uppercase()).collect(),
    )
}

fn expand(
    view: &impl Catalogue,
    root: &str,
    rows: &HashMap<String, Value>,
    ordered: &[String],
) -> Result<Vec<String>> {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (id, row) in rows {
        for parent in parents(row)? {
            children.entry(text(parent)?).or_default().push(id);
        }
    }
    let mut pending = vec![root];
    let mut seen = HashSet::new();
    let mut seen_work = HashSet::new();
    let mut resolved = vec![];
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let current = rows.get(id).filter(|r| active(r)).ok_or_else(conflict)?;
        let members = if id == root {
            ordered.to_vec()
        } else {
            view.member_ids(id)?
        };
        for w in members {
            if seen_work.insert(w.clone()) {
                resolved.push(w);
            }
        }
        if current["type"] == "volume"
            && let Some(group) = children.get_mut(id)
        {
            group.sort_by_cached_key(|v| collation(v));
            pending.extend(group.iter().rev().copied());
        }
    }
    Ok(resolved)
}

pub(super) fn organize(
    view: &impl Catalogue,
    draft: &mut Value,
    mut parent: Value,
    ordered: &[String],
    units: &mut Vec<Value>,
    out: &mut Vec<Change>,
) -> Result<()> {
    let root = identifier(text(&parent["collectionId"])?)?.to_owned();
    if let Some(ty) = draft["settings"]["structure"].get("collectionType") {
        parent["type"] = ty.clone();
    }
    let mut rows = HashMap::new();
    let mut ids = Vec::new();
    for row in view.collections()? {
        let id = identifier(text(&row["collectionId"])?)?.to_owned();
        if !scoped(view, &row) || rows.insert(id.clone(), row).is_some() {
            return Err(conflict());
        }
        ids.push(id);
    }
    let old = rows
        .insert(root.clone(), parent.clone())
        .ok_or_else(conflict)?;
    if old.get("revision").and_then(Value::as_u64).unwrap_or(0)
        != revision(&draft["changes"]["target"]["revision"])?
    {
        return Err(conflict());
    }
    let mut state = view.organization()?;
    if state
        .get("tenantId")
        .is_some_and(|v| v != view.scope().tenant)
        || state
            .get("creatorId")
            .is_some_and(|v| v != view.scope().creator)
    {
        return Err(Error::AccessDenied.into());
    }
    if draft["hierarchy"]["state"] == "draft" {
        hierarchy(view, draft, &parent, &mut rows, &ids, &mut state, out)?;
    }
    validate(&rows)?;
    let mut members = vec![];
    for (position, id) in ordered.iter().enumerate() {
        work(view, id)?;
        members.push(json!({"collectionId":root,"workId":id,"position":position,"addedAt":parent["updatedAt"]}));
    }
    save(view, &mut state, &parent, Some(members), out)?;
    if draft["hierarchy"]["state"] == "applied"
        && draft["settings"]["structure"]["collectionType"] == "volume"
    {
        let resolved = expand(view, &root, &rows, ordered)?;
        let members: HashSet<&str> = resolved.iter().map(String::as_str).collect();
        units.retain(|r| r["id"].as_str().is_none_or(|id| !members.contains(id)));
        for id in &resolved {
            units.push(work(view, id)?);
        }
        draft["releaseScope"] = json!({"workIds":resolved});
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn member_order_matches_editor_identifiers() {
        let mut ids = ["2", "A", "b", "a", "B", "_", "-", "z", "a_", "A-", "1"];
        ids.sort_by_cached_key(|s| collation(s));
        assert_eq!(
            ids,
            ["_", "-", "1", "2", "a", "A", "a_", "A-", "b", "B", "z"]
        );
    }
}
