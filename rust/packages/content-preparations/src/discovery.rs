use super::*;
use std::collections::BTreeMap;

/// A lookup hint. Never authorizes access or carries a user-selected actor.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Candidate {
    pub draft_id: String,
    pub operation_id: String,
}

/// Select from a complete, same-home draft and operation inventory. The
/// cursor affects fairness only. Every candidate must be reloaded by next()
/// under current authority. The caller can skip denied candidates and
/// continue to another, then report access denied if none were eligible.
pub fn candidates(
    scope: Scope<'_>,
    drafts: &[Value],
    operations: &[Value],
    after: Option<&str>,
) -> Result<Vec<Candidate>> {
    identifier(scope.creator)?;
    if scope.cell.trim().is_empty() || scope.tenant.trim().is_empty() {
        return Err(InvalidInput);
    }
    let mut index = BTreeMap::new();
    for draft in drafts {
        if draft["tenantId"] != scope.tenant
            || draft["creatorId"] != scope.creator
            || draft["state"] != "accepted"
        {
            continue;
        }
        let id = identifier(text(&draft["id"])?)?;
        require(index.insert(id, None).is_none())?;
    }
    let mut seen = HashSet::new();
    for op in operations {
        if op["state"] != "accepted" {
            continue;
        }
        let snapshot = &op["draft"];
        let Some(slot) = snapshot["id"].as_str().and_then(|id| index.get_mut(id)) else {
            continue;
        };
        require(snapshot["tenantId"] == scope.tenant && snapshot["creatorId"] == scope.creator)?;
        let op_id = identifier(text(&op["id"])?)?;
        require(slot.replace(op_id).is_none() && seen.insert(op_id))?;
    }
    let mut due = index
        .into_iter()
        .filter_map(|(draft, operation)| {
            operation.map(|id| Candidate {
                draft_id: draft.into(),
                operation_id: id.into(),
            })
        })
        .collect::<Vec<_>>();
    if let Some(cursor) = after {
        let start = due.partition_point(|item| item.draft_id.as_str() <= cursor);
        due.rotate_left(start);
    }
    Ok(due)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Scope<'static> {
        Scope {
            tenant: "t",
            cell: "home",
            creator: "c",
        }
    }
    fn record(id: &str) -> Value {
        json!({"id":id,"tenantId":"t","creatorId":"c","state":"accepted"})
    }
    fn operation(id: &str) -> Value {
        json!({"id":format!("save-{id}"),"state":"accepted","draft":record(id)})
    }
    #[test]
    fn rotates_and_filters_without_claiming_or_disclosing_an_actor() {
        let mut foreign = record("x");
        foreign["creatorId"] = json!("other");
        let mut unrelated = record("y");
        unrelated["tenantId"] = json!("other");
        let mut draft = record("z");
        draft["state"] = json!("draft");
        let drafts = [
            foreign,
            record("b"),
            unrelated,
            record("c"),
            record("a"),
            draft,
        ];
        let ops = [
            operation("c"),
            operation("x"),
            operation("y"),
            operation("z"),
            operation("a"),
        ];
        let due = candidates(scope(), &drafts, &ops, Some("b")).unwrap();
        assert_eq!(
            due,
            vec![
                Candidate {
                    draft_id: "c".into(),
                    operation_id: "save-c".into()
                },
                Candidate {
                    draft_id: "a".into(),
                    operation_id: "save-a".into()
                }
            ]
        );
        assert_eq!(
            candidates(scope(), &drafts, &ops, Some("c")).unwrap(),
            candidates(scope(), &drafts, &ops, None).unwrap()
        );
    }
    #[test]
    fn missing_or_terminal_operations_never_create_work() {
        let mut done = operation("a");
        done["state"] = json!("completed");
        assert!(
            candidates(scope(), &[record("a"), record("b")], &[done], Some("a"))
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn rejects_duplicate_and_cross_home_inputs() {
        let mut wrong = operation("a");
        wrong["draft"]["tenantId"] = json!("other");
        for ops in [vec![wrong], vec![operation("a"), operation("a")]] {
            assert_eq!(
                candidates(scope(), &[record("a")], &ops, None),
                Err(RevisionConflict)
            );
        }
        assert_eq!(
            candidates(scope(), &[record("a"), record("a")], &[], None),
            Err(RevisionConflict)
        );
        assert_eq!(
            candidates(
                Scope {
                    cell: "",
                    ..scope()
                },
                &[],
                &[],
                None
            ),
            Err(InvalidInput)
        );
    }
    #[test]
    fn matches_work_and_collection_slug_rules() {
        let id = "abcde123f";
        assert_eq!(assemble::slug("Été Ａ", "work", id), "e-te-a-abcde123");
        assert_eq!(assemble::slug("Été Ａ", "collection", id), "t-abcde123");
        assert_eq!(assemble::slug("☁", "work", id), "work-abcde123");
    }
    #[test]
    fn checkpoints_preserve_only_the_latest_hundred_operation_ids() {
        let mut d = json!({"revision":4,"review":{},"operationIds":(0..105).collect::<Vec<_>>()});
        progress::checkpoint(&mut d, "end", "clock").unwrap();
        assert_eq!(d["revision"], 5);
        assert_eq!(d["operationIds"][0], 6);
        assert_eq!(d["operationIds"][99], "end");
        assert!(d.get("review").is_none());
    }
}
