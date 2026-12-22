//! Refresh a draft against a single authorized, revision-guarded snapshot.
//! The host resolves each key once even if it appears in multiple roles.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    Work(String),
    Collection(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dependency {
    Revision,
    RevisionAndOrder,
}

/// Supply only scoped records. Order means effective collection membership
/// or canonical asset order, never the client's previous proposed order.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub profile: Value,
    pub ordered_ids: Option<Vec<String>>,
}

#[derive(Default, Debug)]
pub struct References {
    /// Derived by the host from the current actor, never the draft or body.
    pub can_manage_collections: bool,
    /// A confirmed missing unit must be recorded as None. A missing map entry
    /// means the host failed to resolve a dependency and is not a 404.
    pub units: BTreeMap<Unit, Option<Snapshot>>,
}

fn invalid_target() -> Error {
    invalid("Choose a valid content target.")
}
fn unavailable(message: &'static str) -> Error {
    Error {
        status: 404,
        code: "not_found",
        message,
    }
}
pub(super) fn requested_target(target: &Value, can_manage: bool) -> Result<Unit> {
    if target["revision"]
        .as_f64()
        .is_none_or(|n| n.fract() != 0.0 || !(0.0..=MAX_REVISION as f64).contains(&n))
        || target.as_object().is_none_or(|m| {
            m.keys()
                .any(|k| !matches!(k.as_str(), "id" | "kind" | "revision"))
        })
    {
        return Err(invalid("Choose a valid content target."));
    }
    self::target(target, can_manage)
}

pub(super) fn target(row: &Value, can_manage: bool) -> Result<Unit> {
    let id = row["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or_else(invalid_target)?;
    match row["kind"].as_str() {
        Some("work") => Ok(Unit::Work(id.into())),
        Some("collection") if can_manage => Ok(Unit::Collection(id.into())),
        Some("collection") => Err(Error {
            status: 403,
            code: "access_denied",
            message: "Collection management requires a Manager or administrator.",
        }),
        _ => Err(invalid_target()),
    }
}

// Use the same traversal to collect dependencies and to update the draft.
// Never traverse history, source versions in a recipe or immutable receipts.
fn visit(
    row: &mut Value,
    can_manage: bool,
    mut f: impl FnMut(Unit, Dependency, &mut Value) -> Result<()>,
) -> Result<()> {
    let mut next = |value: &mut Value, need| f(target(value, can_manage)?, need, value);
    for item in row["units"].as_array_mut().ok_or_else(damaged)? {
        next(item, Dependency::Revision)?;
    }
    for item in row["objects"].as_array_mut().ok_or_else(damaged)? {
        for key in ["existingCollection", "existingWork", "result"] {
            if let Some(unit) = item.get_mut(key).filter(|v| !v.is_null()) {
                next(unit, Dependency::Revision)?;
            }
        }
    }
    if let Some(unit) = row
        .get_mut("entry")
        .ok_or_else(damaged)?
        .get_mut("target")
        .filter(|v| !v.is_null())
    {
        next(unit, Dependency::Revision)?;
    }
    if let Some(hierarchy) = row.get_mut("hierarchy").filter(|v| !v.is_null()) {
        for item in hierarchy["children"].as_array_mut().ok_or_else(damaged)? {
            next(item, Dependency::Revision)?;
        }
    }
    if let Some(changes) = row.get_mut("changes").filter(|v| !v.is_null()) {
        next(
            changes.get_mut("target").ok_or_else(damaged)?,
            Dependency::RevisionAndOrder,
        )?;
    }
    for preview in row["previews"].as_array_mut().ok_or_else(damaged)? {
        next(
            preview.get_mut("target").ok_or_else(damaged)?,
            Dependency::Revision,
        )?;
    }
    Ok(())
}

impl Command<'_> {
    /// Call only after the receipt lookup. Do not resolve references on a replay.
    pub fn dependencies(
        &self,
        scope: Scope<'_>,
        draft: &Value,
        can_manage_collections: bool,
    ) -> Result<BTreeMap<Unit, Dependency>> {
        if self.action != Intent::RefreshReferences {
            return Err(damaged());
        }
        self.editable(scope, Some(draft))?;
        let mut needs = BTreeMap::new();
        visit(
            &mut draft.clone(),
            can_manage_collections,
            |unit, need, _| {
                let prior = needs.entry(unit).or_insert(need);
                if need == Dependency::RevisionAndOrder {
                    *prior = need
                }
                Ok(())
            },
        )?;
        Ok(needs)
    }

    /// The host must condition its write on all profiles and ordered sources,
    /// including membership generations, and revalidate access at commit.
    pub fn plan_refresh(
        &self,
        scope: Scope<'_>,
        state: State<'_>,
        now: &str,
        references: &References,
    ) -> Result<Plan> {
        if self.action != Intent::RefreshReferences {
            return Err(damaged());
        }
        let receipt = state.receipt;
        let plan = self.edit(scope, state, now, Some(references))?;
        if let Some(stored) = receipt {
            // A replay requires current authority. Do not consult newer targets,
            // depend on a newer draft or expose stored order after a role change.
            let mut versions = BTreeMap::new();
            visit(
                &mut stored["result"].clone(),
                references.can_manage_collections,
                |unit, _, reference| {
                    let rev = reference["revision"]
                        .as_u64()
                        .filter(|v| *v <= MAX_REVISION)
                        .ok_or_else(damaged)?;
                    if versions.insert(unit, rev).is_some_and(|v| v != rev) {
                        return Err(damaged());
                    }
                    Ok(())
                },
            )?;
        }
        Ok(plan)
    }
}

pub(super) fn profile_revision(row: &Value, scope: Scope<'_>, unit: &Unit) -> Result<u64> {
    let (field, id) = match unit {
        Unit::Collection(id) => ("collectionId", id),
        Unit::Work(id) => ("workId", id),
    };
    if row[field] != id.as_str() {
        return Err(damaged());
    }
    let revision = match row.get("revision") {
        None | Some(Value::Null) => 0,
        Some(n) => n
            .as_u64()
            .filter(|v| *v <= MAX_REVISION)
            .ok_or_else(invalid_target)?,
    };
    if row["creatorId"] != scope.creator
        || row["tenantId"] != scope.tenant
        || matches!(row["status"].as_str(), Some("archived" | "deleted"))
        || ["deletedAt", "archivedAt"]
            .iter()
            .any(|key| !row[key].is_null() && row[key] != "")
        || row["managementState"] == "archived"
    {
        return Err(unavailable(
            "Choose available content owned by this Creator Identity.",
        ));
    }
    Ok(revision)
}

impl References {
    /// Saves and reviews must observe the stated revision. Only an explicit
    /// reference refresh may replace a stale version with a new one.
    pub(super) fn check(&self, scope: Scope<'_>, reference: &Value) -> Result<()> {
        let unit = requested_target(reference, self.can_manage_collections)?;
        let found = self
            .units
            .get(&unit)
            .ok_or_else(damaged)?
            .as_ref()
            .ok_or_else(|| {
                unavailable("Choose available content owned by this Creator Identity.")
            })?;
        let revision = profile_revision(&found.profile, scope, &unit)?;
        if reference["revision"].as_f64() != Some(revision as f64) {
            return Err(conflict("The content changed. Refresh its preparation."));
        }
        Ok(())
    }

    pub(super) fn apply(&self, scope: Scope<'_>, row: &mut Value) -> Result<()> {
        let mut order = None;
        visit(row, self.can_manage_collections, |unit, need, reference| {
            let snapshot = self
                .units
                .get(&unit)
                .ok_or_else(damaged)?
                .as_ref()
                .ok_or_else(|| unavailable("A referenced content unit is unavailable."))?;
            reference["revision"] = profile_revision(&snapshot.profile, scope, &unit)?.into();
            if need == Dependency::RevisionAndOrder {
                order = Some(snapshot.ordered_ids.as_deref().ok_or_else(damaged)?);
            }
            Ok(())
        })?;
        if !row["hierarchy"].is_null() {
            row["hierarchy"]["state"] = json!("draft")
        }
        if let Some(current) = order {
            let change = &mut row["changes"];
            let additions = change["additions"].as_array().ok_or_else(damaged)?;
            let mut ids = Vec::new();
            let mut seen = BTreeSet::new();
            for item in current
                .iter()
                .map(|s| Some(s.as_str()))
                .chain(additions.iter().map(Value::as_str))
            {
                let id = item.filter(|s| valid_id(s)).ok_or_else(damaged)?;
                if seen.insert(id) {
                    ids.push(id)
                }
            }
            change["orderedIds"] = json!(ids);
            change["state"] = json!("draft");
        }
        for preview in row["previews"].as_array_mut().ok_or_else(damaged)? {
            preview
                .as_object_mut()
                .ok_or_else(damaged)?
                .remove("representationIds");
        }
        Ok(())
    }
}

pub(super) fn complete(result: &Value) -> bool {
    result["state"] == "draft"
        && (result["hierarchy"].is_null() || result["hierarchy"]["state"] == "draft")
        && (result["changes"].is_null() || result["changes"]["state"] == "draft")
        && result["previews"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|p| p.get("representationIds").is_none()))
}
