use super::*;

pub(super) struct Replay<'a> {
    pub(super) ids: Vec<String>,
    pub(super) pending: Option<Child<'a>>,
}

pub(super) struct Child<'a> {
    original: &'a Value,
    key: String,
    digest: String,
    work_id: Option<String>,
    support: Vec<&'a Value>,
}

impl<'a> Child<'a> {
    fn new(snapshot: &'a Value, op: &str, original: &'a Value, single: bool) -> Result<Self> {
        let id = text(&original["id"])?;
        let key = fingerprint(&json!([op, id]));
        if !original["existingCollection"].is_null() {
            let digest = fingerprint(
                &json!({"action":"reference-child","operationId":op,"original":original}),
            );
            return Ok(Self {
                original,
                key,
                digest,
                work_id: None,
                support: vec![],
            });
        }
        let digest = fingerprint(&json!({"action":"assemble","operationId":op,"originalId":id}));
        let mut support = vec![];
        let work_id = if !original["existingWork"].is_null() {
            identifier(text(&original["existingWork"]["id"])?)?.to_owned()
        } else {
            let part = if snapshot["arrangement"] == "work" {
                "work"
            } else {
                id
            };
            let work_id = fingerprint(&json!([snapshot["id"], part]))[..40].to_owned();
            for item in list(&snapshot["objects"])? {
                if matches!(item["role"].as_str(), Some("cover" | "attachment")) {
                    let targets = list(&item["targets"])?;
                    if (single && targets.is_empty())
                        || targets.iter().any(|t| t == id || t == &work_id)
                    {
                        support.push(item)
                    }
                }
            }
            work_id
        };
        Ok(Self {
            original,
            key,
            digest,
            work_id: Some(work_id),
            support,
        })
    }
    fn project(&self, current: &mut Value, result: Option<&Value>, at: &str) -> Result<()> {
        let reference = if let Some(work_id) = &self.work_id {
            let reference = result.ok_or(RevisionConflict)?;
            require(reference["kind"] == "work" && reference["id"] == *work_id)?;
            revision(&reference["revision"])?;
            if !self.original["existingWork"].is_null() {
                require(self.original["existingWork"] == *reference)?;
            } else {
                current["updatedAt"] = json!(at);
            }
            let units = current["units"].as_array_mut().ok_or(InvalidInput)?;
            units.retain(|u| u["id"] != *work_id);
            units.push(reference.clone());
            reference
        } else {
            require(
                self.original["existingCollection"]["kind"] == "collection"
                    && result.is_none_or(Value::is_null),
            )?;
            &self.original["existingCollection"]
        };
        for item in current["objects"].as_array_mut().ok_or(InvalidInput)? {
            if item["id"] == self.original["id"]
                || self.support.iter().any(|s| s["id"] == item["id"])
            {
                item["result"] = reference.clone();
            }
        }
        Ok(())
    }
    pub(super) fn execute(
        self,
        view: &impl View,
        snapshot: &Value,
        mut current: Value,
        writes: &mut Vec<Write>,
        at: &str,
    ) -> Result<()> {
        let result = if let Some(work_id) = &self.work_id {
            if !self.original["existingWork"].is_null() {
                target(view, &self.original["existingWork"])?;
                Some(self.original["existingWork"].clone())
            } else {
                let mut assembly = assemble::Assembly::open(
                    view,
                    snapshot,
                    &current,
                    work_id,
                    self.original,
                    at,
                    writes,
                )?;
                for item in &self.support {
                    assembly.attach(item)?;
                }
                Some(assembly.finish()?)
            }
        } else {
            target(view, &self.original["existingCollection"])?;
            None
        };
        self.project(&mut current, result.as_ref(), at)?;
        writes.push(Write::PutDraft { value: current });
        receipt(writes, self.key, self.digest, result, at);
        Ok(())
    }
}

pub(super) fn checkpoint(draft: &mut Value, operation: &str, at: &str) -> Result<()> {
    draft["revision"] = json!(next_revision(&draft["revision"])?);
    draft["updatedAt"] = json!(at);
    draft.as_object_mut().ok_or(InvalidInput)?.remove("review");
    let ops = draft["operationIds"].as_array_mut().ok_or(InvalidInput)?;
    ops.drain(..ops.len().saturating_sub(99));
    ops.push(json!(operation));
    Ok(())
}

/// Derive all work identities and child progress from the original receipt.
/// A later child without its predecessor is an inconsistent record. Never
/// silently fill that gap, reuse the worker's identity or mint another ID.
pub(super) fn reconstruct<'a>(
    view: &impl View,
    current: &Value,
    snapshot: &'a Value,
    operation: &str,
) -> Result<Replay<'a>> {
    let mut expected = snapshot.clone();
    expected["state"] = json!("accepted");
    let updated = text(&current["updatedAt"])?;
    checkpoint(&mut expected, operation, updated)?;
    let objects = list(&snapshot["objects"])?;
    let originals = objects
        .iter()
        .filter(|o| o["role"] == "original")
        .collect::<Vec<_>>();
    let target_work = snapshot["entry"]["target"]["kind"] == "work";
    if snapshot["arrangement"] == "work"
        && snapshot["entry"]["target"].is_null()
        && originals.len() > 1
        && originals.iter().any(|o| !o["existingWork"].is_null())
    {
        return Err(Error::UnsupportedOperation);
    }
    if originals.is_empty() && snapshot["entry"]["target"].is_null() {
        return Err(InvalidInput);
    }
    let single = originals.len() == 1;
    // Several originals may deliberately advance the same Work. Only its
    // final receipt in the committed prefix identifies its current revision.
    let mut committed = std::collections::BTreeMap::new();
    let mut ids = vec![];
    let mut pending = None;
    for original in originals {
        if target_work && original["existingCollection"].is_null() {
            if original["result"].is_null() {
                ids.push(text(&original["id"])?.to_owned())
            }
            continue;
        }
        let child = Child::new(snapshot, operation, original, single)?;
        if let Some(done) = view.read(Record::Receipt, &child.key)? {
            // The source service reopens referenced child collections even
            // when a receipt exists. Do not drop an intervening withdrawal.
            if child.work_id.is_none() {
                target(view, &original["existingCollection"])?;
            }

            require(pending.is_none() && done["digest"] == child.digest)?;
            child.project(&mut expected, done.get("result"), updated)?;
            if let Some(id) = child.work_id {
                let created = original["existingWork"].is_null();
                committed.insert(id.clone(), (done["result"].clone(), created));
                ids.push(id)
            }
        } else if pending.is_none() {
            pending = Some(child)
        }
    }
    if target_work {
        for item in objects {
            if matches!(item["role"].as_str(), Some("cover" | "attachment"))
                && item["result"].is_null()
            {
                ids.push(text(&item["id"])?.to_owned())
            }
        }
    }
    require(expected == *current)?;
    for (id, (reference, created)) in committed {
        if created {
            let row = view.read(Record::Work, &id)?.ok_or(Error::NotFound)?;
            assemble::require_draft(view, &row, &id)?;
            require(row["revision"] == reference["revision"])?;
        } else {
            target(view, &reference)?;
        }
    }
    Ok(Replay { ids, pending })
}
