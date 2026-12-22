//! One conditional child at a time. Reconstruct the accepted progress from
//! the immutable snapshot and the contiguous prefix of completed receipts.
use super::*;

#[derive(Debug)]
pub struct Child<'a> {
    pub(super) parent: &'a Accepted,
    pub(super) current: &'a Value,
    pub(super) original: &'a Value,
    pub(super) scope: Scope<'a>,
    pub(super) reference: Option<Unit>,
    pub(super) work_id: Option<String>,
    pub(super) receipt_key: String,
    digest: String,
}

#[derive(Debug)]
pub enum Step<'a> {
    Child(Child<'a>),
    Assembled(Assembled<'a>),
}

/// Complete the parent separately. Order and repeated IDs are significant
/// until final membership or pending edit projection.
#[derive(Debug)]
pub struct Assembled<'a> {
    pub(super) parent: &'a Accepted,
    pub(super) current: &'a Value,
    pub(super) work_ids: Vec<String>,
}
impl Assembled<'_> {
    pub fn work_ids(&self) -> &[String] {
        &self.work_ids
    }
    pub fn operation_id(&self) -> &str {
        self.parent.operation_id()
    }
    pub fn draft(&self) -> &Value {
        self.current
    }
}

#[derive(Debug, PartialEq)]
pub struct ChildPlan {
    pub receipt_id: String,
    pub receipt: Value,
    pub draft: Value,
    pub work: Option<WorkUpdate>,
}

fn text(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(damaged)
}

fn originals(snapshot: &Value) -> Result<impl Iterator<Item = &Value>> {
    Ok(snapshot["objects"]
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .filter(|r| r["role"] == "original"))
}

fn receipt_id(operation: &str, original: &Value) -> String {
    fingerprint(&json!([operation, original["id"]]))
}

pub(super) fn supports(item: &Value, original: &Value, work_id: &str, single: bool) -> bool {
    matches!(item["role"].as_str(), Some("cover" | "attachment"))
        && item["targets"].as_array().is_some_and(|a| {
            (a.is_empty() && single) || a.iter().any(|v| v == &original["id"] || v == work_id)
        })
}

impl Accepted {
    /// Resolve all these receipt addresses from the current partition.
    /// Absence must be confirmed by the storage adapter.
    pub fn child_ids(&self) -> Result<Vec<String>> {
        let draft = self.snapshot();
        let target = draft["entry"]["target"]["kind"] == "work";
        Ok(originals(draft)?
            .filter(|o| !target || !o["existingCollection"].is_null())
            .map(|o| receipt_id(self.operation_id(), o))
            .collect())
    }
    /// The operation and current draft are the live records, distinct from
    /// the immutable receipt. A completed operation needs its final receipt.
    pub fn next<'a>(
        &'a self,
        scope: Scope<'a>,
        operation: &Value,
        current: &'a Value,
        receipts: &BTreeMap<String, Value>,
        can_manage: bool,
    ) -> Result<Step<'a>> {
        let snapshot = self.snapshot();
        if !scope.owns_draft(snapshot)
            || !scope.owns_draft(current)
            || current["id"] != snapshot["id"]
        {
            return Err(missing());
        }
        manager(snapshot, can_manage)?;
        if operation != &self.operation || current["state"] != "accepted" {
            return Err(conflict(
                "This preparation changed. Reload its current draft before saving.",
            ));
        }
        let Progress {
            expected,
            next,
            work_ids,
        } = self.progress(scope, current, receipts, can_manage)?;
        if &expected != current {
            return Err(damaged());
        }
        if let Some(child) = next {
            return Ok(Step::Child(child));
        }
        Ok(Step::Assembled(Assembled {
            parent: self,
            current,
            work_ids,
        }))
    }
    pub(super) fn progress<'a>(
        &'a self,
        scope: Scope<'a>,
        current: &'a Value,
        receipts: &BTreeMap<String, Value>,
        can_manage: bool,
    ) -> Result<Progress<'a>> {
        let snapshot = self.snapshot();
        let completion = self.completion_id();
        let mut expected = snapshot.clone();
        expected["state"] = json!("accepted");
        let revision = revision(&snapshot["revision"])
            .filter(|n| *n < MAX_REVISION)
            .ok_or_else(damaged)?;
        let mut expected = Edit::advanced(
            expected,
            text(&current["updatedAt"])?,
            revision,
            self.operation_id(),
        )?;
        let mut work_ids = Vec::new();
        let mut next = None;
        let target = snapshot["entry"]["target"]["kind"] == "work";
        for original in originals(snapshot)? {
            if target && original["existingCollection"].is_null() {
                if original["result"].is_null() {
                    work_ids.push(text(&original["id"])?.to_owned())
                }
                continue;
            }
            let child = Child::new(self, current, scope, original, can_manage)?;
            if child.receipt_id() == completion {
                return Err(damaged());
            }
            if let Some(receipt) = receipts.get(child.receipt_id()) {
                if next.is_some() {
                    return Err(damaged());
                }
                child.replay(receipt, &mut expected)?;
                if let Some(id) = child.work_id {
                    work_ids.push(id)
                }
            } else if next.is_none() {
                next = Some(child)
            }
        }
        if target {
            for item in snapshot["objects"].as_array().ok_or_else(damaged)? {
                if matches!(item["role"].as_str(), Some("cover" | "attachment"))
                    && item["result"].is_null()
                {
                    work_ids.push(text(&item["id"])?.to_owned());
                }
            }
        }
        Ok(Progress {
            expected,
            next,
            work_ids,
        })
    }
}

pub(super) struct Progress<'a> {
    pub(super) expected: Value,
    pub(super) next: Option<Child<'a>>,
    pub(super) work_ids: Vec<String>,
}

impl<'a> Child<'a> {
    fn new(
        parent: &'a Accepted,
        current: &'a Value,
        scope: Scope<'a>,
        original: &'a Value,
        can_manage: bool,
    ) -> Result<Self> {
        let op = parent.operation_id();
        let snapshot = parent.snapshot();
        let original_id = text(&original["id"])?;
        let collection = !original["existingCollection"].is_null();
        let reference = if collection {
            let unit = references::requested_target(&original["existingCollection"], can_manage)?;
            if !matches!(unit, Unit::Collection(_)) || !original["existingWork"].is_null() {
                return Err(damaged());
            }
            Some(unit)
        } else if !original["existingWork"].is_null() {
            let unit = references::requested_target(&original["existingWork"], can_manage)?;
            if !matches!(unit, Unit::Work(_)) {
                return Err(damaged());
            }
            Some(unit)
        } else {
            None
        };
        let work_id = match &reference {
            Some(Unit::Collection(_)) => None,
            Some(Unit::Work(id)) => Some(id.clone()),
            None => {
                let identity = if snapshot["arrangement"] == "work" {
                    "work"
                } else {
                    original_id
                };
                Some(fingerprint(&json!([snapshot["id"], identity]))[..40].to_owned())
            }
        };
        let digest = if collection {
            fingerprint(&json!({"action":"reference-child","operationId":op,"original":original}))
        } else {
            fingerprint(&json!({"action":"assemble","operationId":op,"originalId":original_id}))
        };
        Ok(Self {
            parent,
            current,
            scope,
            original,
            reference,
            work_id,
            receipt_key: receipt_id(op, original),
            digest,
        })
    }
    pub fn receipt_id(&self) -> &str {
        &self.receipt_key
    }
    pub fn reference(&self) -> Option<&Unit> {
        self.reference.as_ref()
    }
    pub fn work_id(&self) -> Option<&str> {
        self.work_id.as_deref()
    }
    fn target(&self) -> &Value {
        if matches!(self.reference, Some(Unit::Collection(_))) {
            &self.original["existingCollection"]
        } else {
            &self.original["existingWork"]
        }
    }
    pub(super) fn single(&self) -> Result<bool> {
        Ok(originals(self.parent.snapshot())?.count() == 1)
    }
    fn apply(&self, row: &mut Value, result: &Value) -> Result<()> {
        let single = self.single()?;
        let mut found = false;
        for item in row["objects"].as_array_mut().ok_or_else(damaged)? {
            if item["id"] == self.original["id"] {
                if found {
                    return Err(damaged());
                }
                found = true;
                item["result"] = result.clone();
            } else if self.reference.is_none()
                && supports(
                    item,
                    self.original,
                    self.work_id().ok_or_else(damaged)?,
                    single,
                )
            {
                item["result"] = result.clone();
            }
        }
        if !found {
            return Err(damaged());
        }
        if let Some(id) = self.work_id() {
            let units = row["units"].as_array_mut().ok_or_else(damaged)?;
            units.retain(|u| u["id"] != id);
            units.push(result.clone());
        }
        Ok(())
    }
    fn replay(&self, receipt: &Value, row: &mut Value) -> Result<()> {
        if receipt["digest"] != self.digest {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        text(&receipt["createdAt"])?;
        let result = match &self.reference {
            Some(Unit::Collection(_)) => {
                if receipt.get("result").is_some() {
                    return Err(damaged());
                }
                self.target()
            }
            Some(Unit::Work(_)) => {
                if receipt["result"] != *self.target() {
                    return Err(damaged());
                }
                self.target()
            }
            None => {
                let reference = &receipt["result"];
                if reference["kind"] != "work"
                    || reference["id"] != self.work_id().ok_or_else(damaged)?
                    || revision(&reference["revision"]).is_none()
                    || reference.as_object().is_none_or(|r| r.len() != 3)
                {
                    return Err(damaged());
                }
                reference
            }
        };
        self.apply(row, result)
    }
    pub(super) fn finish(
        &self,
        result: &Value,
        work: Option<WorkUpdate>,
        now: &str,
    ) -> Result<ChildPlan> {
        if now.is_empty() {
            return Err(damaged());
        }
        let mut draft = self.current.clone();
        self.apply(&mut draft, result)?;
        if work.is_some() {
            draft["updatedAt"] = json!(now);
        }
        let mut receipt = json!({"digest":self.digest,"createdAt":now});
        if self.work_id.is_some() {
            receipt["result"] = result.clone()
        }
        Ok(ChildPlan {
            draft,
            receipt,
            receipt_id: self.receipt_key.clone(),
            work,
        })
    }
    pub fn link(&self, references: &References, now: &str) -> Result<ChildPlan> {
        self.reference.as_ref().ok_or_else(damaged)?;
        manager(self.parent.snapshot(), references.can_manage_collections)?;
        references.check(self.scope, self.target())?;
        self.finish(self.target(), None, now)
    }
}
