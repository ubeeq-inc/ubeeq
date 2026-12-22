use super::*;

/// Every write is conditioned on its original key. New history is
/// append-only. Existing mutable rows need the old value as well as
/// the state fence. Transaction cancellation requires a fresh read.
#[derive(Debug, PartialEq)]
pub enum Guard {
    Absent,
    Header { revision: u64, creator: String },
    Graph { revision: u64 },
    Previous(Value),
}
#[derive(Debug, PartialEq)]
pub struct Write {
    pub item: Value,
    pub guard: Guard,
}

/// Include authorization, catalog, lease and alias guards in this count.
/// Enforce the combined encoded transaction byte limit separately.
pub fn check_budget(items: usize) -> Result<()> {
    if items > 100 {
        return Err(budget(
            "Too many metadata operations. Review destinations separately.",
        ));
    }
    Ok(())
}
fn within_limit(item: &Value, message: &'static str) -> Result<()> {
    if serde_json::to_vec(item).map_err(|_| invalid())?.len() > 350_000 {
        return Err(budget(message));
    }
    Ok(())
}
const ITEM_LIMIT: &str = "This metadata record exceeds its storage limit.";
fn values<'a>(records: &'a Value, group: &str) -> Result<&'a [Value]> {
    records[group]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(invalid)
}

impl Partition<'_> {
    /// Produce a conditional metadata sidecar, never a standalone
    /// authorization decision. Use a complete, freshly loaded snapshot,
    /// the original request revisions and a server-authored plan.
    pub fn writes(
        &self,
        before: &Value,
        expected_revision: u64,
        expected_collection_revision: u64,
        plan: &Plan,
    ) -> Result<Vec<Write>> {
        if number(&before["revision"])? != expected_revision {
            return Err(invalid());
        }
        if plan.graph.is_some() != plan.expected_graph_revision.is_some() {
            return Err(invalid());
        }
        if let Some(c) = &plan.collection {
            self.scoped(c)?
        }
        validate_metadata_commit(
            &json!({"tenantId":self.tenant,"creatorId":self.creator,"collectionId":self.id,
            "expectedRevision":expected_revision,"state":plan.state,"expectedCollectionRevision":expected_collection_revision,
            "collection":plan.collection,"expectedGraphRevision":plan.expected_graph_revision,"graph":plan.graph}),
        )?;

        let mut header = plan.state.as_object().ok_or_else(invalid)?.clone();
        for group in GROUPS {
            header.remove(group);
        }
        let header = Value::Object(header);
        self.scoped(&header)?;
        validated_header(&header)?;
        let item = json!({"PK":self.key,"SK":"STATE","revision":header["revision"],"creatorId":self.creator,"header":header});
        within_limit(&item, ITEM_LIMIT)?;
        let mut items = vec![Write {
            item,
            guard: if expected_revision == 0 {
                Guard::Absent
            } else {
                Guard::Header {
                    revision: expected_revision,
                    creator: self.creator.to_owned(),
                }
            },
        }];
        for group in GROUPS {
            let mut previous = BTreeMap::new();
            for old in values(before, group)? {
                self.scoped(old)?;
                if previous.insert(sort_key(group, old)?, old).is_some() {
                    return Err(invalid());
                }
            }
            let immutable = !matches!(group, "connections" | "proposals");
            let mut seen = BTreeSet::new();
            for value in values(&plan.state, group)? {
                self.scoped(value)?;
                let key = sort_key(group, value)?;
                if !seen.insert(key.clone()) {
                    return Err(invalid());
                }
                let guard = match previous.remove(&key) {
                    None => Guard::Absent,
                    Some(old) if old == value => continue,
                    Some(_) if immutable => {
                        return Err(Error::new(
                            "invalid_request",
                            "Historical metadata records are immutable.",
                        ));
                    }
                    Some(old) => Guard::Previous(old.clone()),
                };
                let item = json!({"PK":self.key,"SK":key,"group":group,"value":value});
                within_limit(&item, ITEM_LIMIT)?;
                items.push(Write { item, guard });
                check_budget(items.len())?;
            }
            if !previous.is_empty() {
                return Err(Error::new(
                    "invalid_request",
                    if immutable {
                        "Historical metadata records cannot be removed."
                    } else {
                        "Detach existing relationships or supersede proposals before archiving."
                    },
                ));
            }
        }
        if let Some(graph) = &plan.graph {
            if !graph["routes"].is_array() {
                return Err(invalid());
            }
            let item =
                json!({"PK":GRAPH_PK,"SK":GRAPH_SK,"revision":graph["revision"],"graph":graph});
            within_limit(
                &item,
                "Metadata route reservations exceed their storage budget.",
            )?;
            let revision = plan.expected_graph_revision.ok_or_else(invalid)?;
            let guard = if revision == 0 {
                Guard::Absent
            } else {
                Guard::Graph { revision }
            };
            items.push(Write { item, guard });
        }
        check_budget(items.len())?;
        Ok(items)
    }
}
