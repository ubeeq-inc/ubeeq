//! Capture exactly the reviewed collection graph. A parent represents its
//! own ordered placements followed by its children in UI collation order.
use super::*;
use crate::commands::changes::collation;
use std::collections::BTreeMap;
type Rows = BTreeMap<String, (Value, Vec<Value>)>;
#[derive(Default)]
pub(super) struct Graph {
    rows: Rows,
    children: BTreeMap<String, Vec<String>>,
}

impl Graph {
    pub fn load(view: &impl Studio, host: &impl work::Execution, draft: &Value) -> Result<Self> {
        let mut graph = Self::default();
        let mut by_id = BTreeMap::new();
        for row in view.collections()? {
            if !scoped(view, &row) || wrong_home(view, &row) {
                return Err(Error::AccessDenied.into());
            }
            let id = identifier(text(&row["collectionId"])?)?.to_owned();
            if !row["volumeIds"].is_null() {
                for parent in list(&row["volumeIds"])? {
                    graph
                        .children
                        .entry(identifier(text(parent)?)?.to_owned())
                        .or_default()
                        .push(id.clone());
                }
            }
            if by_id.insert(id, row).is_some() {
                return Err(stale());
            }
        }
        for group in graph.children.values_mut() {
            group.sort_by_cached_key(|s| collation(s));
        }
        let mut pending = vec![];
        for unit in galleries(draft)? {
            let id = text(&unit["id"])?;
            if by_id.get(id) != Some(&bound_target(view, unit)?) {
                return Err(stale());
            }
            pending.push(id.to_owned());
        }
        if let Some(refs) = draft["hierarchy"].get("children") {
            for r in list(refs)? {
                pending.push(identifier(text(&r["id"])?)?.to_owned());
            }
        }
        while let Some(id) = pending.pop() {
            if graph.rows.contains_key(&id) {
                continue;
            }
            let row = by_id.remove(&id).ok_or_else(stale)?;
            if !row["deletedAt"].is_null()
                || !row["archivedAt"].is_null()
                || matches!(row["status"].as_str(), Some("deleted" | "archived"))
                || row["managementState"] == "archived"
            {
                return Err(stale());
            }
            if row["type"] == "volume" {
                if let Some(group) = graph.children.get(&id) {
                    pending.extend(group.iter().cloned());
                }
            } else if graph.children.contains_key(&id) {
                return Err(stale());
            }
            let mut members = host.members(&id)?;
            let (mut works, mut positions) = (HashSet::new(), HashSet::new());
            for m in &members {
                if wrong_home(view, m)
                    || m["collectionId"] != id
                    || !works.insert(identifier(text(&m["workId"])?)?)
                    || !positions.insert(revision(&m["position"])?)
                {
                    return Err(stale());
                }
            }
            members.sort_by_key(|m| m["position"].as_u64());
            graph.rows.insert(id, (row, members));
        }
        Ok(graph)
    }

    pub fn resolve(&self, root: &str) -> Result<Vec<String>> {
        let mut queue = vec![(root, true)];
        let (mut path, mut seen, mut works) = (HashSet::new(), HashSet::new(), HashSet::new());
        let mut ids = vec![];
        while let Some((id, enter)) = queue.pop() {
            if !enter {
                path.remove(id);
                seen.insert(id);
                continue;
            }
            if seen.contains(id) {
                continue;
            }
            if !path.insert(id) {
                return Err(stale());
            }
            let (_, members) = self.rows.get(id).ok_or_else(stale)?;
            for m in members {
                let key = text(&m["workId"])?;
                if works.insert(key) {
                    ids.push(key.to_owned());
                }
            }
            queue.push((id, false));
            if let Some(children) = self.children.get(id) {
                queue.extend(children.iter().rev().map(|s| (s.as_str(), true)));
            }
        }
        Ok(ids)
    }

    pub fn replace(
        &mut self,
        id: &str,
        collection: &Value,
        preview: Option<&[Value]>,
    ) -> Result<()> {
        let (row, members) = self.rows.get_mut(id).ok_or_else(stale)?;
        *row = collection.clone();
        if let Some(rows) = preview {
            *members = rows.to_vec();
        }
        Ok(())
    }

    // Re-reading a previously committed gallery must recognize our revision
    // bump and reject any other change, including a replacement membership
    // with the same count or a withdrawal on the same destination.
    pub fn checkpoint(
        &self,
        view: &impl Studio,
        draft: &Value,
        release: &Value,
        state: &Value,
        destination: &str,
    ) -> Result<String> {
        if wrong_home(view, state) {
            return Err(Error::AccessDenied.into());
        }
        let mut publications = BTreeMap::new();
        for p in list(&state["publications"])? {
            if p["destination"] != destination {
                continue;
            }
            let id = text(&p["collectionId"])?;
            if self.rows.contains_key(id)
                && (wrong_home(view, p) || publications.insert(id, p).is_some())
            {
                return Err(stale());
            }
        }
        let scope = view.scope();
        Ok(fingerprint(&json!([
            "native-collection-v1",
            scope.tenant,
            scope.creator,
            scope.cell,
            view.actor(),
            destination,
            release,
            draft,
            self.rows,
            publications
        ])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_descendant_appears_once_and_cycles_fail() {
        let mut graph = Graph::default();
        for (k, work) in [("root", "a"), ("left", "a"), ("right", "b"), ("child", "c")] {
            graph
                .rows
                .insert(k.to_string(), (json!({}), vec![json!({"workId":work})]));
        }
        graph
            .children
            .insert("root".into(), vec!["left".into(), "right".into()]);
        graph.children.insert("left".into(), vec!["child".into()]);
        graph.children.insert("right".into(), vec!["child".into()]);
        assert_eq!(graph.resolve("root").unwrap(), ["a", "c", "b"]);
        graph.children.insert("child".into(), vec!["root".into()]);
        assert!(graph.resolve("root").is_err());
    }
}
