//! Use the editor's grouping order and the complete, ordered membership
//! records (including addedAt and representationId), never a count or set.
use super::{
    Error, Evidence, Result, Studio, Value, bound_target, fingerprint, identifier, issue, json,
    list, scoped, text, unavailable, wrong_home,
};
use crate::commands::changes::collation;
use std::collections::{HashMap, HashSet};

pub(super) fn digest(view: &impl Studio, host: &impl Evidence, draft: &Value) -> Result<String> {
    if draft["hierarchy"]["state"] == "draft" {
        return Err(issue(
            "changes_pending",
            "Review and apply the included grouping references before publication.",
        ));
    }
    let refs = draft["hierarchy"]
        .get("children")
        .map(list)
        .transpose()?
        .unwrap_or_default();
    if refs.is_empty() {
        return Ok(fingerprint(&json!([])));
    }
    let rows = view.collections()?;
    let mut by_id = HashMap::new();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for row in &rows {
        if !scoped(view, row) || wrong_home(view, row) {
            return Err(Error::AccessDenied.into());
        }
        let id = identifier(text(&row["collectionId"])?)?;
        if by_id.insert(id, row).is_some() {
            return Err(unavailable());
        }
        if !row["volumeIds"].is_null() {
            for parent in list(&row["volumeIds"])? {
                children.entry(text(parent)?).or_default().push(id);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut evidence = vec![];
    for r in refs {
        let current = bound_target(view, r)?;
        let root = identifier(text(&r["id"])?)?;
        if r["kind"] != "collection" || by_id.get(root).copied() != Some(&current) {
            return Err(unavailable());
        }
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if seen.len() > 40 {
                return Err(issue(
                    "preparation_too_large",
                    "Review a hierarchy with up to 40 included groupings at a time.",
                ));
            }
            let row = by_id
                .get(id)
                .filter(|r| {
                    r["deletedAt"].is_null()
                        && r["archivedAt"].is_null()
                        && !matches!(r["status"].as_str(), Some("archived" | "deleted"))
                        && r["managementState"] != "archived"
                })
                .ok_or_else(|| issue("review_stale", "An included grouping is unavailable."))?;
            let members = host.members(id)?;
            if members
                .iter()
                .any(|m| m["collectionId"] != id || wrong_home(view, m) || !m["workId"].is_string())
            {
                return Err(unavailable());
            }
            evidence.push(json!([row, members]));
            if row["type"] == "volume"
                && let Some(group) = children.get_mut(id)
            {
                group.sort_by_cached_key(|v| collation(v));
                pending.extend(group.iter().rev().copied());
            }
        }
    }
    Ok(fingerprint(&json!(evidence)))
}
