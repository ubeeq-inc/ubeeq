//! Conditional edits to an existing preparation. A patch can select
//! identities already in the draft, never supply a new Work or a file.
use super::objects::{objects as draft_objects, present};
use super::*;
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct Revise<'a> {
    edit: Edit<'a>,
    patch: &'a Value,
}

fn manager() -> Error {
    Error {
        status: 403,
        code: "access_denied",
        message: "Collection creation requires a Manager or administrator.",
    }
}

fn distinct<'a>(items: &'a Value, max: usize, message: &'static str) -> Result<Vec<&'a str>> {
    let items = items
        .as_array()
        .filter(|a| a.len() <= max)
        .ok_or_else(|| invalid(message))?;
    let mut seen = BTreeSet::new();
    items
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|id| seen.insert(*id))
                .ok_or_else(|| invalid(message))
        })
        .collect()
}

fn hierarchy(row: &mut Value, ids: &Value) -> Result<()> {
    const MESSAGE: &str = "Choose up to 25 distinct child groupings.";
    let selected = distinct(ids, 25, MESSAGE)?;
    let previous = match row["hierarchy"].get("children") {
        None => &[][..],
        Some(value) => value.as_array().ok_or_else(damaged)?.as_slice(),
    };
    let items = draft_objects(row)?;
    if previous
        .iter()
        .map(|r| r["id"].as_str())
        .eq(selected.iter().map(|id| Some(*id)))
    {
        return Ok(());
    }
    let available = previous.iter().chain(
        items
            .iter()
            .filter(|item| item["role"] == "original")
            .filter_map(|item| item.get("existingCollection")),
    );
    let children = selected
        .into_iter()
        .map(|id| {
            available
                .clone()
                .find(|r| r["id"] == id)
                .cloned()
                .ok_or_else(|| invalid(MESSAGE))
        })
        .collect::<Result<Vec<_>>>()?;
    row["hierarchy"] = json!({"children":children,"state":"draft"});
    Ok(())
}

fn classify(row: &mut Value, input: &Value) -> Result<()> {
    let duplicate = || invalid("Choose distinct intake objects.");
    let changes = input
        .as_array()
        .filter(|a| a.len() <= 250)
        .ok_or_else(duplicate)?;
    let mut seen = BTreeSet::new();
    if changes
        .iter()
        .any(|change| !seen.insert(change["id"].as_str()))
    {
        return Err(duplicate());
    }
    // The editor applies classifications in order. A later target sees the
    // new role of an earlier item. Validate the complete result on save.
    for change in changes {
        let items = draft_objects(row)?;
        let index = items
            .iter()
            .position(|v| v["id"] == change["id"])
            .ok_or_else(|| invalid("An intake object changed."))?;
        let item = &items[index];
        if present(&item["result"])
            && !present(&item["existingCollection"])
            && change["role"] != item["role"]
        {
            return Err(conflict(
                "This object already belongs to a saved Work. Edit its supporting relationships without changing its identity.",
            ));
        }
        let units = row["units"].as_array().ok_or_else(damaged)?;
        if change["targets"].as_array().is_some_and(|a| a.len() > 250) {
            return Err(invalid("Invalid intake object."));
        }
        let targets = change["targets"]
            .as_array()
            .filter(|targets| {
                targets.iter().all(|id| {
                    id.is_string()
                        && (row["entry"]["target"]["id"] == *id
                            || units.iter().any(|u| u["id"] == *id)
                            || items
                                .iter()
                                .any(|v| v["role"] == "original" && v["id"] == *id))
                })
            })
            .ok_or_else(|| invalid("Choose targets from this preparation."))?;
        let item = &mut row["objects"][index];
        item["role"] = change["role"].clone();
        item["targets"] = Value::Array(targets.clone());
        if item["role"] == "preview" && present(&item["sourceFileId"]) {
            item["provenance"] = json!("uploaded_prepared");
        }
    }
    Ok(())
}

fn reorder(row: &mut Value, order: &Value) -> Result<()> {
    const MESSAGE: &str = "Include each intake object exactly once.";
    let current = draft_objects(row)?;
    let ids = distinct(order, current.len(), MESSAGE)?;
    if ids.len() != current.len() {
        return Err(invalid(MESSAGE));
    }
    let ordered = ids
        .into_iter()
        .map(|id| {
            current
                .iter()
                .find(|v| v["id"] == id)
                .cloned()
                .ok_or_else(|| invalid(MESSAGE))
        })
        .collect::<Result<Vec<_>>>()?;
    row["objects"] = Value::Array(ordered);
    Ok(())
}

fn pending(row: &mut Value, patch: &Value) -> Result<()> {
    if !["pendingOrder", "primaryId", "componentMetadata"]
        .iter()
        .any(|k| patch.get(k).is_some())
    {
        return Ok(());
    }
    if !row["changes"].is_object() {
        return Err(invalid(
            "Choose an existing content unit before editing its contents.",
        ));
    }
    let changes = &mut row["changes"];
    for (field, target) in [
        ("pendingOrder", "orderedIds"),
        ("primaryId", "primaryId"),
        ("componentMetadata", "componentMetadata"),
    ] {
        if let Some(v) = patch.get(field)
            && Some(v) != changes.get(target)
        {
            changes["state"] = json!("draft");
        }
    }
    if let Some(order) = patch.get("pendingOrder") {
        const MESSAGE: &str = "Choose distinct existing or staged content references.";
        let ids = distinct(order, 250, MESSAGE)?;
        let retained = changes["orderedIds"].as_array().ok_or_else(damaged)?;
        let additions = changes["additions"].as_array().ok_or_else(damaged)?;
        if ids
            .iter()
            .any(|s| !retained.iter().chain(additions).any(|v| v == *s))
        {
            return Err(invalid(MESSAGE));
        }
        changes["orderedIds"] = order.clone();
        if let Some(primary) = changes["primaryId"].as_str()
            && !ids.contains(&primary)
        {
            if let Some(first) = ids.first() {
                changes["primaryId"] = json!(first)
            } else {
                changes
                    .as_object_mut()
                    .ok_or_else(damaged)?
                    .remove("primaryId");
            }
        }
        if let Some(meta) = changes.get_mut("componentMetadata") {
            meta.as_object_mut()
                .ok_or_else(damaged)?
                .retain(|id, _| ids.contains(&id.as_str()));
        }
    }
    let retained = changes["orderedIds"].as_array().ok_or_else(damaged)?;
    if let Some(primary) = patch.get("primaryId") {
        if !primary.is_string() || !retained.contains(primary) {
            return Err(invalid("Choose a retained component as primary."));
        }
        changes["primaryId"] = primary.clone();
    }
    if let Some(meta) = patch.get("componentMetadata") {
        let entries = meta
            .as_object()
            .filter(|v| v.len() <= 250)
            .ok_or_else(|| invalid("Choose bounded component details."))?;
        let retained = changes["orderedIds"].as_array().ok_or_else(damaged)?;
        for (id, fields) in entries {
            if !retained.iter().any(|v| v == id.as_str())
                || !fields.as_object().is_some_and(|map| {
                    map.iter().all(|(k, v)| {
                        matches!(k.as_str(), "caption" | "altText")
                            && v.as_str()
                                .is_some_and(|text| text.encode_utf16().count() <= 2000)
                    })
                })
            {
                return Err(invalid("Choose valid captions and alternative text."));
            }
        }
        changes["componentMetadata"] = meta.clone();
    }
    Ok(())
}

fn apply(row: &mut Value, patch: &Value, can_manage: bool) -> Result<()> {
    if !patch.as_object().is_some_and(|m| {
        m.keys().all(|k| {
            matches!(
                k.as_str(),
                "title"
                    | "arrangement"
                    | "arrangementConfirmed"
                    | "checkpoint"
                    | "settings"
                    | "classifications"
                    | "objectOrder"
                    | "pendingOrder"
                    | "primaryId"
                    | "componentMetadata"
                    | "childCollectionIds"
            )
        })
    }) {
        return Err(invalid("Unsupported preparation change."));
    }
    if let Some(title) = patch.get("title") {
        if !title
            .as_str()
            .is_some_and(|s| s.encode_utf16().count() <= 300)
        {
            return Err(invalid("Use a title of up to 300 characters."));
        }
        row["title"] = title.clone();
    }
    if let Some(choice) = patch.get("arrangement") {
        if !row["units"].as_array().ok_or_else(damaged)?.is_empty() && choice != &row["arrangement"]
        {
            return Err(conflict(
                "Saved Works keep their identities. Start another preparation to use a different arrangement.",
            ));
        }
        if choice == "collection" && !can_manage {
            return Err(manager());
        }
        if !matches!(
            choice.as_str(),
            Some("work" | "collection" | "separate_works")
        ) || present(&row["entry"]["target"]) && *choice != row["entry"]["target"]["kind"]
        {
            return Err(invalid("Keep additions within the selected content unit."));
        }
        row["arrangement"] = choice.clone();
    }
    if let Some(confirmed) = patch.get("arrangementConfirmed") {
        if !confirmed.is_boolean() {
            return Err(invalid("Confirm the proposed arrangement."));
        }
        row["arrangementConfirmed"] = confirmed.clone();
    }
    if let Some(section) = patch.get("checkpoint") {
        if !matches!(
            section.as_str(),
            Some("content" | "organize" | "access" | "preview" | "publish" | "announce" | "review")
        ) {
            return Err(invalid("Choose a preparation section."));
        }
        row["checkpoint"] = section.clone();
    }
    if let Some(settings) = patch.get("settings") {
        validation::draft_settings(settings)?;
        row["settings"] = settings.clone();
    }
    if let Some(ids) = patch.get("childCollectionIds") {
        hierarchy(row, ids)?
    }
    if let Some(input) = patch.get("classifications") {
        classify(row, input)?
    }
    if let Some(order) = patch.get("objectOrder") {
        reorder(row, order)?
    }
    pending(row, patch)?;
    let entry = &row["entry"];
    let inferred = crate::intake::infer(entry, draft_objects(row)?)?;
    if row["arrangement"].is_null()
        || inferred["needsChoice"] == false
            && !present(&entry["target"])
            && entry["intent"] == "new"
            && row["arrangementConfirmed"] != true
    {
        row["arrangement"] = inferred["arrangement"].clone();
    }
    Ok(())
}

impl<'a> Revise<'a> {
    pub fn parse(id: &'a str, body: &'a Value) -> Result<Self> {
        let mut identity = json!({"action":"revise","id":id});
        for field in ["expectedRevision", "patch"] {
            if let Some(v) = body.get(field) {
                identity[field] = v.clone()
            }
        }
        Ok(Self {
            edit: Edit::parse(id, body, identity)?,
            patch: &body["patch"],
        })
    }
    pub fn operation_id(&self) -> &str {
        self.edit.operation
    }
    pub fn workflow_id(&self) -> &str {
        self.edit.id
    }

    /// The host verifies current editor authority for every invocation.
    /// Supply the manager decision from that same scoped observation.
    pub fn plan(
        &self,
        scope: Scope<'_>,
        draft: Option<&Value>,
        receipt: Option<&Value>,
        can_manage: bool,
        now: &str,
    ) -> Result<Plan> {
        if let Some(previous) = receipt {
            let replay = self
                .edit
                .replay(scope, previous, |r| r["state"] == "draft")?;
            if self.patch["arrangement"] == "collection" && !can_manage {
                return Err(manager());
            }
            return Ok(replay);
        }
        let rev = self.edit.editable(scope, draft)?;
        let mut row = draft.ok_or_else(missing)?.clone();
        apply(&mut row, self.patch, can_manage)?;
        self.edit.save(row, now, rev)
    }
}
