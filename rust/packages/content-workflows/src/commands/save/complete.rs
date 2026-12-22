//! Complete an accepted save with one conditional transaction. A lost
//! reply returns the prior editor view even if a later draft has changed.
use super::*;

#[derive(Debug, PartialEq)]
pub struct Completion {
    pub response: Value,
    pub draft: Value,
    pub operation: Value,
    pub receipt_id: String,
    pub receipt: Value,
    /// When present, commit the organization, profile and membership together.
    pub organization: Option<Value>,
}

fn nonempty(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or_else(damaged)
}

/// Resolve the original save identity for an explicit resume request.
/// Supply a complete scoped list. A draft with no pending operation has
/// nothing to run. Ambiguous matches require reconciliation.
pub fn resume(
    scope: Scope<'_>,
    id: &str,
    row: &Value,
    operations: &[Value],
    can_manage: bool,
) -> Result<Option<Value>> {
    if !scope.owns_draft(row) || row["id"] != id {
        return Err(missing());
    }
    if row["state"] != "accepted" {
        return Ok(None);
    }
    manager(row, can_manage)?;
    let mut matches = operations
        .iter()
        .filter(|o| o["state"] == "accepted" && o["draft"]["id"] == id);
    let Some(op) = matches.next() else {
        return Ok(None);
    };
    let snapshot = &op["draft"];
    let op_id = nonempty(&op["id"])?;
    let original = revision(&snapshot["revision"])
        .filter(|n| *n < MAX_REVISION)
        .ok_or_else(damaged)?;
    if matches.next().is_some()
        || !scope.owns_draft(snapshot)
        || !valid_id(op_id)
        || snapshot["state"] != "draft"
        || row["revision"] != original + 1
        || row["operationIds"].as_array().and_then(|a| a.last()) != Some(&op["id"])
    {
        return Err(damaged());
    }
    manager(snapshot, can_manage)?;
    Ok(Some(
        json!({"operationId":op_id,"expectedRevision":original}),
    ))
}

fn ordered(prior: &Value, extra: &[String]) -> Result<Value> {
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for value in prior.as_array().ok_or_else(damaged)? {
        let id = nonempty(value)?;
        if seen.insert(id) {
            ids.push(id)
        }
    }
    for id in extra {
        if seen.insert(id.as_str()) {
            ids.push(id)
        }
    }
    Ok(json!(ids))
}

fn prepend(row: &mut Value, reference: Value) -> Result<()> {
    let units = row["units"].as_array_mut().ok_or_else(damaged)?;
    units.retain(|unit| unit["id"] != reference["id"]);
    units.insert(0, reference);
    Ok(())
}
fn edit(row: &mut Value, original: &Value, ids: &[String]) -> Result<()> {
    let target = &original["entry"]["target"];
    let mut changes = original["changes"].clone();
    if changes["target"] != *target {
        return Err(damaged());
    }
    let additions = changes["additions"].as_array().ok_or_else(damaged)?;
    let fresh: Vec<_> = ids
        .iter()
        .filter(|id| !additions.iter().any(|x| x == id.as_str()))
        .cloned()
        .collect();
    if !fresh.is_empty() {
        changes["state"] = json!("draft")
    }
    if changes["primaryId"].is_null() {
        changes
            .as_object_mut()
            .ok_or_else(damaged)?
            .remove("primaryId");
        if target["kind"] == "work"
            && let Some(cover) = original["objects"]
                .as_array()
                .ok_or_else(damaged)?
                .iter()
                .find(|v| v["role"] == "cover" && v["result"].is_null())
        {
            changes["primaryId"] = cover["id"].clone();
        }
    }
    changes["additions"] = ordered(&changes["additions"], ids)?;
    changes["orderedIds"] = ordered(&changes["orderedIds"], &fresh)?;
    row["changes"] = changes;
    prepend(row, target.clone())
}
fn hierarchy(row: &mut Value, ids: &[String]) -> Result<()> {
    if row["hierarchy"].is_null() {
        return Ok(());
    }
    let omitted: BTreeSet<String> = row["objects"]
        .as_array()
        .ok_or_else(damaged)?
        .iter()
        .filter(|v| v["role"] == "excluded")
        .filter_map(|v| v["existingCollection"]["id"].as_str().map(str::to_owned))
        .collect();
    row["hierarchy"]["children"]
        .as_array_mut()
        .ok_or_else(damaged)?
        .retain(|r| r["id"].as_str().is_none_or(|s| !omitted.contains(s)));
    if row["hierarchy"]["state"] == "draft" && row["changes"].is_null() {
        let target = row["units"]
            .as_array()
            .ok_or_else(damaged)?
            .iter()
            .find(|r| r["kind"] == "collection")
            .ok_or_else(damaged)?;
        row["changes"] = json!({"id":format!("changes-{}",nonempty(&row["id"])?),"target":target,
            "orderedIds":ordered(&json!([]),ids)?,"additions":[],"replacements":[],"state":"draft"});
    }
    Ok(())
}

impl Accepted {
    pub fn completion_id(&self) -> String {
        fingerprint(&json!([self.operation_id(), "complete"]))
    }
    fn completion_digest(&self) -> String {
        fingerprint(&json!({"action":"complete-draft","operationId":self.operation_id()}))
    }
    fn completed(&self, now: &str) -> Value {
        let mut op = self.operation.clone();
        op["state"] = json!("completed");
        op["completedAt"] = json!(now);
        op
    }
    fn review(
        &self,
        mut row: Value,
        ids: &[String],
        collection_revision: Option<u64>,
        now: &str,
    ) -> Result<Value> {
        let original = self.snapshot();
        if !original["entry"]["target"].is_null() {
            edit(&mut row, original, ids)?
        } else if let Some(id) = self.collection_id() {
            let rev = collection_revision.ok_or_else(damaged)?;
            if let Some(unit) = row["units"]
                .as_array()
                .ok_or_else(damaged)?
                .iter()
                .find(|u| u["id"] == id)
                && (unit["kind"] != "collection" || unit["revision"].as_u64() != Some(rev - 1))
            {
                return Err(damaged());
            }
            prepend(
                &mut row,
                json!({"kind":"collection","id":id,"revision":rev}),
            )?;
        }
        hierarchy(&mut row, ids)?;
        row["state"] = json!("draft");
        row["checkpoint"] = json!("review");
        let prior = revision(&row["revision"])
            .filter(|n| *n < MAX_REVISION)
            .ok_or_else(damaged)?;
        Edit::advanced(row, now, prior, &self.completion_id())
    }

    /// No mutations on replay. Verify the private result against the same
    /// accepted snapshot and every receipt before projecting the response.
    pub fn replay_completion(
        &self,
        scope: Scope<'_>,
        operation: &Value,
        children: &BTreeMap<String, Value>,
        receipt: &Value,
        can_manage: bool,
    ) -> Result<Value> {
        let original = self.snapshot();
        if !scope.owns_draft(original) {
            return Err(missing());
        }
        manager(original, can_manage)?;
        if !original["entry"]["target"].is_null() {
            references::requested_target(&original["entry"]["target"], can_manage)?;
        }
        if receipt["digest"] != self.completion_digest() {
            return Err(conflict(
                "This operation identity was used with different content.",
            ));
        }
        nonempty(&receipt["createdAt"])?;
        if operation != &self.completed(nonempty(&operation["completedAt"])?) {
            return Err(damaged());
        }
        let row = &receipt["result"];
        let now = nonempty(&row["updatedAt"])?;
        let progress = self.progress(scope, row, children, can_manage)?;
        if progress.next.is_some() {
            return Err(damaged());
        }
        let rev = revision(&row["units"][0]["revision"]);
        let expected = self.review(progress.expected, &progress.work_ids, rev, now)?;
        if expected != *row {
            return Err(damaged());
        }
        draft(row).map_err(Into::into)
    }
}

impl Assembled<'_> {
    /// Resolve the target, referenced children and latest unit versions
    /// before applying the final edit. Intake IDs on a pending Work edit
    /// are local proposals and must never become Work keys.
    pub fn dependencies(&self, can_manage: bool) -> Result<BTreeMap<Unit, Value>> {
        let snapshot = self.parent.snapshot();
        manager(snapshot, can_manage)?;
        let mut units = BTreeMap::new();
        let mut require = |v: &Value| -> Result<()> {
            let unit = references::requested_target(v, can_manage)?;
            if units.insert(unit, v.clone()).is_some_and(|old| old != *v) {
                return Err(damaged());
            }
            Ok(())
        };
        let target = &snapshot["entry"]["target"];
        if !target.is_null() {
            require(target)?
        }
        for object in snapshot["objects"].as_array().ok_or_else(damaged)? {
            if object["role"] == "original" && !object["existingCollection"].is_null() {
                require(&object["existingCollection"])?
            }
        }
        if target["kind"] != "work" {
            let current = self.current["units"].as_array().ok_or_else(damaged)?;
            for id in &self.work_ids {
                require(
                    current
                        .iter()
                        .find(|r| r["kind"] == "work" && r["id"] == id.as_str())
                        .ok_or_else(damaged)?,
                )?;
            }
        }
        Ok(units)
    }

    /// Commit all writes in a single transaction, guarding every record
    /// used to authorize and prepare this plan. Insert the receipt once.
    pub fn complete(
        &self,
        scope: Scope<'_>,
        refs: &References,
        organization: Option<Organization<'_>>,
        now: &str,
    ) -> Result<Completion> {
        if !scope.owns_draft(self.current) {
            return Err(missing());
        }
        for reference in self.dependencies(refs.can_manage_collections)?.values() {
            refs.check(scope, reference)?;
        }
        let organization = match (self.parent.collection_id(), organization) {
            (Some(id), Some(input)) => Some(self.organize(scope, &id, refs, input, now)?),
            (None, None) => None,
            _ => return Err(damaged()),
        };
        let collection_revision = organization
            .as_ref()
            .and_then(|v| revision(&v["collection"]["revision"]));
        let row = self.parent.review(
            self.current.clone(),
            &self.work_ids,
            collection_revision,
            now,
        )?;
        Ok(Completion {
            response: draft(&row)?,
            operation: self.parent.completed(now),
            receipt_id: self.parent.completion_id(),
            receipt: json!({"digest":self.parent.completion_digest(),"result":row,"createdAt":now}),
            draft: row,
            organization,
        })
    }
}
